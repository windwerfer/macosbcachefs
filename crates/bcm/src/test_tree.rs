// SPDX-License-Identifier: GPL-2.0
//! A tree in memory for the tests, with entries that cannot be read, and a
//! target disk of limited size.

use crate::doubt::{Doubt, Evidence};
use crate::host::{Host, Id, System};
use crate::out::Out;
use crate::trust::{self, CutOff};
use crate::walk::{File as Inode, Listed, MAX_MEMORY, Tree, too_many_names};
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::posix::mode::umode_t;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcm_core::error::{Class, Error, Result};
use bcm_core::listing::Kind;
use bcm_core::names::escape;
use rustix::fs::{Dir, Mode, OFlags, openat};
use rustix::io::Errno;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::ops::Range;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const DIR: u16 = 0o040_755;
const FILE: u16 = 0o100_644;
const SYMLINK: u16 = 0o120_777;
const PIPE: u16 = 0o010_644;

/// A read gives this much at a time.
pub const PIECE: usize = 4096;

#[derive(Default)]
struct Node {
    mode: u16,
    size: u64,
    data: Vec<u8>,
    /// It is read in extents of this many bytes, of which these cannot be.
    extent: usize,
    bad: Vec<Range<usize>>,
    doubt: Option<u64>,
    /// What leads to it is damaged.
    /// The part of the index that is damaged, if one is.
    unverified: Option<&'static str>,
    cut_off: bool,
    /// The size to which it was being cut.
    cut_to: Option<u64>,
    unchecked: bool,
    /// Where its extents are cannot be read here.
    blind: Range<usize>,
    entries: Vec<(Vec<u8>, u64)>,
    doubtful_names: bool,
    /// What its directory says it is, if not what it is.
    listed: Option<Kind>,
    /// Reading a symlink's target fails, or a directory after its entries.
    fails: bool,
}

/// Every node by its inode number.
pub struct TestTree {
    nodes: HashMap<u64, Node>,
    next: u64,
    damaged: Cell<bool>,
    /// The file that shows it, once what there is against it is asked for.
    damage_at: Option<u64>,
    disk_missing: bool,
    /// The entries that their inodes do not know, by directory and name.
    wrong: HashSet<(u64, Vec<u8>)>,
    /// The entries that are listed and not found, and the directories in which looking for
    /// any name fails.
    misplaced: HashSet<(u64, Vec<u8>)>,
    no_lookups: HashSet<u64>,
    /// The entry that only the first listing of its directory has.
    vanishing: Option<(u64, Vec<u8>)>,
    vanished: Cell<bool>,
    reads: Cell<u64>,
    inodes_read: Cell<u64>,
    /// What cuts() says, if not the truth.
    cuts: Option<Vec<u64>>,
    memory: u64,
    cut_offs_unread: bool,
    unreached: Vec<u32>,
}

impl TestTree {
    pub fn new() -> Self {
        let root = Node {
            mode: DIR,
            ..Node::default()
        };
        TestTree {
            nodes: HashMap::from([(SubvolInum::ROOT.inum, root)]),
            next: SubvolInum::ROOT.inum + 1,
            damaged: Cell::new(false),
            damage_at: None,
            disk_missing: false,
            wrong: HashSet::new(),
            misplaced: HashSet::new(),
            no_lookups: HashSet::new(),
            vanishing: None,
            vanished: Cell::new(false),
            reads: Cell::new(0),
            inodes_read: Cell::new(0),
            cuts: None,
            memory: MAX_MEMORY,
            cut_offs_unread: false,
            unreached: Vec::new(),
        }
    }

    fn find(&self, path: &str) -> u64 {
        path.split('/')
            .filter(|c| !c.is_empty())
            .fold(SubvolInum::ROOT.inum, |dir, name| {
                let mut entries = self.nodes[&dir].entries.iter();
                entries.find(|e| e.0 == name.as_bytes()).unwrap().1
            })
    }

    /// A dirent at @path, whose directory exists, to inode @inum.
    fn link(&mut self, path: &str, inum: u64) {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = self.find(dir);
        let entries = &mut self.nodes.get_mut(&dir).unwrap().entries;
        entries.push((name.as_bytes().to_vec(), inum));
    }

    fn add(mut self, path: &str, node: Node) -> Self {
        self.link(path, self.next);
        self.nodes.insert(self.next, node);
        self.next += 1;
        self
    }

    pub fn dir(self, path: &str) -> Self {
        let mode = DIR;
        self.add(
            path,
            Node {
                mode,
                ..Node::default()
            },
        )
    }

    pub fn file(self, path: &str, data: &[u8]) -> Self {
        self.file_cut(path, data, data.len())
    }

    /// A file of which only the first @good bytes can be read.
    pub fn file_cut(self, path: &str, data: &[u8], good: usize) -> Self {
        self.file_in(path, data, PIECE, std::iter::once(good..data.len()))
    }

    /// A file in extents of @extent bytes; those numbered @bad cannot be read.
    pub fn file_bad(self, path: &str, data: &[u8], extent: usize, bad: &[usize]) -> Self {
        let bad = bad.iter().map(|b| b * extent..(b + 1) * extent);
        self.file_in(path, data, extent, bad)
    }

    fn file_in(
        self,
        path: &str,
        data: &[u8],
        extent: usize,
        bad: impl Iterator<Item = Range<usize>>,
    ) -> Self {
        let node = Node {
            mode: FILE,
            size: data.len() as u64,
            data: data.to_vec(),
            extent,
            bad: bad.collect(),
            ..Node::default()
        };
        self.add(path, node)
    }

    /// A file whose data and extents cannot be read in @gone.
    pub fn file_blind(mut self, path: &str, data: &[u8], gone: Range<usize>) -> Self {
        self = self.file_in(path, data, PIECE, std::iter::once(gone.clone()));
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().blind = gone;
        self
    }

    /// The extents of @path do not fit its inode. On an image that is damaged() it is
    /// damaged then, up to @missing bytes gone.
    pub fn doubtful(mut self, path: &str, missing: u64) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().doubt = Some(missing);
        self
    }

    /// The data of @path has no checksum.
    pub fn unchecked(mut self, path: &str) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().unchecked = true;
        self
    }

    /// What leads to @path is damaged.
    pub fn unverified(self, path: &str) -> Self {
        self.unverified_by(path, "inodes")
    }

    /// The part @index of what leads to @path is damaged.
    pub fn unverified_by(mut self, path: &str, index: &'static str) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().unverified = Some(index);
        self
    }

    /// The inode that @path leads to does not know of that entry.
    pub fn wrong_entry(mut self, path: &str) -> Self {
        let entry = self.entry(path);
        self.wrong.insert(entry);
        self
    }

    /// The entry @path is not where a look-up looks for it.
    pub fn misplaced(mut self, path: &str) -> Self {
        let entry = self.entry(path);
        self.misplaced.insert(entry);
        self
    }

    /// The directory and the name of @path.
    fn entry(&self, path: &str) -> (u64, Vec<u8>) {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        (self.find(dir), name.into())
    }

    /// Looking for any name in directory @path fails; it can be listed.
    pub fn no_lookups(mut self, path: &str) -> Self {
        let dir = self.find(path);
        self.no_lookups.insert(dir);
        self
    }

    /// The entry @path is missing from the second listing of its directory on.
    pub fn vanishing(mut self, path: &str) -> Self {
        self.vanishing = Some(self.entry(path));
        self
    }

    /// A change of the length of @path was cut off.
    pub fn cut_off_file(mut self, path: &str) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().cut_off = true;
        self
    }

    /// The file @path was being cut to @size, and still has its old one.
    pub fn being_cut(mut self, path: &str, size: u64) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().cut_to = Some(size);
        self
    }

    /// No folder leads to the subvolumes with these @ids.
    pub fn unreached(mut self, ids: &[u32]) -> Self {
        self.unreached = ids.to_vec();
        self
    }

    /// Which changes of a length were cut off cannot all be read.
    pub fn cut_offs_unread(mut self) -> Self {
        self.cut_offs_unread = true;
        self
    }

    /// Its directory says that @path is a @kind.
    pub fn listed_as(mut self, path: &str, kind: Kind) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().listed = Some(kind);
        self
    }

    /// The names in directory @path are in a damaged place.
    pub fn doubtful_dir(mut self, path: &str) -> Self {
        let dir = self.find(path);
        self.nodes.get_mut(&dir).unwrap().doubtful_names = true;
        self
    }

    /// cuts() says @cuts of every file.
    pub fn cut_at(mut self, cuts: &[u64]) -> Self {
        self.cuts = Some(cuts.to_vec());
        self
    }

    /// Only @bytes may be held of what is in it.
    pub fn memory(mut self, bytes: u64) -> Self {
        self.memory = bytes;
        self
    }

    /// How many reads of files there were.
    pub fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// How many inodes were asked for.
    pub fn inodes_read(&self) -> u64 {
        self.inodes_read.get()
    }

    /// A file whose inode says @size, without data.
    pub fn file_of(self, path: &str, size: u64) -> Self {
        let node = Node {
            mode: FILE,
            size,
            ..Node::default()
        };
        self.add(path, node)
    }

    /// `fs/` lost something of it.
    pub fn damaged(self) -> Self {
        self.damaged.set(true);
        self
    }

    /// `fs/` finds that it lost something when it reads where the data of @path is.
    pub fn damage_at(mut self, path: &str) -> Self {
        self.damage_at = Some(self.find(path));
        self
    }

    /// Not all its disks were given.
    pub fn without_a_disk(mut self) -> Self {
        self.disk_missing = true;
        self
    }

    /// A file in the root with a name that no path can have.
    pub fn file_named(self, name: &[u8], data: &[u8]) -> Self {
        self.file("\u{1}", data).last_named(name)
    }

    pub fn dir_named(self, name: &[u8]) -> Self {
        self.dir("\u{1}").last_named(name)
    }

    fn last_named(mut self, name: &[u8]) -> Self {
        let root = self.nodes.get_mut(&SubvolInum::ROOT.inum).unwrap();
        root.entries.last_mut().unwrap().0 = name.to_vec();
        self
    }

    /// The mode of @path but for its kind.
    pub fn perm(mut self, path: &str, perm: u16) -> Self {
        let node = self.find(path);
        let mode = &mut self.nodes.get_mut(&node).unwrap().mode;
        *mode = *mode & 0o170_000 | perm;
        self
    }

    pub fn pipe(self, path: &str) -> Self {
        let mode = PIPE;
        self.add(
            path,
            Node {
                mode,
                ..Node::default()
            },
        )
    }

    pub fn symlink(self, path: &str, to: &[u8]) -> Self {
        let node = Node {
            mode: SYMLINK,
            size: to.len() as u64,
            data: to.to_vec(),
            ..Node::default()
        };
        self.add(path, node)
    }

    /// A symlink whose target cannot be read.
    pub fn bad_symlink(self, path: &str) -> Self {
        let node = Node {
            mode: SYMLINK,
            size: 5,
            fails: true,
            ..Node::default()
        };
        self.add(path, node)
    }

    /// Reading directory @path fails after the entries it has.
    pub fn cut_dir(mut self, path: &str) -> Self {
        let dir = self.find(path);
        self.nodes.get_mut(&dir).unwrap().fails = true;
        self
    }

    /// A dirent whose inode is gone.
    pub fn no_inode(mut self, path: &str) -> Self {
        self.link(path, self.next);
        self.next += 1;
        self
    }

    /// A dirent at @path to the directory, or the file, at @to.
    pub fn loop_to(mut self, path: &str, to: &str) -> Self {
        self.link(path, self.find(to));
        self
    }

    /// The changes of a length that were cut off, as far as @file is one.
    fn cut_offs(&self, file: SubvolInum) -> CutOff {
        let mut files = CutOff::default();
        let node = &self.nodes[&file.inum];
        if node.cut_off {
            files.add(file.subvol, file.inum);
        }
        if let Some(size) = node.cut_to {
            files.add_cut(file.subvol, file.inum, size);
        }
        if self.cut_offs_unread {
            files.incomplete();
        }
        files
    }

    fn node(&self, inum: SubvolInum) -> Result<&Node> {
        self.nodes
            .get(&inum.inum)
            .ok_or_else(|| Error::new(Class::Read, format!("inode 1:{}: ENOENT", inum.inum)))
    }
}

fn unless(fails: bool, what: &str) -> Result<()> {
    match fails {
        true => Err(Error::new(Class::Read, format!("{what}: EIO"))),
        false => Ok(()),
    }
}

impl Tree for TestTree {
    fn inode(&self, inum: SubvolInum) -> Result<InodeUnpacked> {
        self.inodes_read.set(self.inodes_read.get() + 1);
        let node = self.node(inum)?;
        let bi = InodeUnpacked {
            bi_mode: umode_t(node.mode),
            bi_size: node.size,
            ..InodeUnpacked::default()
        };
        Ok(self.cut_offs(inum).finished(inum, bi))
    }

    fn lookup(
        &self,
        dir: SubvolInum,
        _: &InodeUnpacked,
        name: &[u8],
    ) -> Result<Option<SubvolInum>> {
        unless(self.no_lookups.contains(&dir.inum), "a lookup")?;
        if self.misplaced.contains(&(dir.inum, name.to_vec())) {
            return Ok(None);
        }
        let mut entries = self.node(dir)?.entries.iter();
        Ok(entries.find(|e| e.0 == name).map(|e| SubvolInum {
            subvol: dir.subvol,
            inum: e.1,
        }))
    }

    fn readdir_within(
        &self,
        dir: SubvolInum,
        _: &InodeUnpacked,
        room: u64,
    ) -> (Vec<Listed>, Result<()>) {
        let node = &self.nodes[&dir.inum];
        let listed = |(name, inum): &(Vec<u8>, u64)| Listed {
            name: name.clone(),
            kind: self
                .nodes
                .get(inum)
                .and_then(|n| n.listed.or(Kind::from_mode(n.mode.into()))),
        };
        let mut entries: Vec<_> = node.entries.iter().map(listed).collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some((_, name)) = self.vanishing.as_ref().filter(|v| v.0 == dir.inum)
            && self.vanished.replace(true)
        {
            entries.retain(|e| e.name != *name);
        }
        let mut left = Some(room);
        let fits = |e: &Listed| {
            left = left.and_then(|left| left.checked_sub(e.bytes()));
            left.is_some()
        };
        let all = entries.len();
        let entries: Vec<_> = entries.into_iter().take_while(fits).collect();
        if entries.len() < all {
            return (entries, Err(too_many_names(room)));
        }
        (entries, unless(node.fails, "reading a directory"))
    }

    fn piece(&self) -> u64 {
        PIECE as u64
    }

    fn damaged(&self) -> bool {
        self.damaged.get()
    }

    fn disk_missing(&self) -> bool {
        self.disk_missing
    }

    fn read(&self, file: Inode<'_>, range: Range<u64>) -> Result<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
        let node = self.node(file.0)?;
        let range = range.start as usize..range.end as usize;
        let meets = |b: &Range<usize>| b.start < range.end && range.start < b.end;
        unless(node.bad.iter().any(meets), "reading file data")?;
        Ok(node.data[range].to_vec())
    }

    fn cuts(&self, file: Inode<'_>, range: Range<u64>) -> Option<Vec<u64>> {
        let node = &self.nodes[&file.0.inum];
        let blind = node.blind.start as u64..node.blind.end as u64;
        if range.start < blind.end && blind.start < range.end {
            return None;
        }
        let all = || (0..range.end).step_by(node.extent);
        Some(self.cuts.clone().unwrap_or_else(|| all().collect()))
    }

    fn data_from(&self, file: Inode<'_>, from: u64) -> Option<u64> {
        let node = &self.nodes[&file.0.inum];
        (from < node.data.len() as u64).then_some(from)
    }

    fn evidence(&self, file: Inode<'_>) -> Evidence {
        if self.damage_at == Some(file.0.inum) {
            self.damaged.set(true);
        }
        let node = &self.nodes[&file.0.inum];
        let doubt = node.doubt.map(|missing| Doubt {
            why: "its extents are wrong".into(),
            missing,
        });
        Evidence {
            index: node.unverified.map(Into::into),
            unchecked: node.unchecked,
            ..Evidence::of_the_extents(doubt, self.damaged.get())
        }
        .and(self.cut_off(file.0))
    }

    fn inode_evidence(&self, file: SubvolInum) -> Evidence {
        let index = self.nodes[&file.inum].unverified;
        let of_it = index.map(Evidence::of_the_index);
        of_it.filter(Evidence::of_the_inodes).unwrap_or_default()
    }

    fn names_back(&self, dir: Inode<'_>, name: &[u8]) -> Evidence {
        let mut entries = self.nodes[&dir.0.inum].entries.iter();
        let inum = entries.find(|e| e.0 == name).map(|e| e.1);
        let other = inum
            .and_then(|inum| self.nodes.get(&inum))
            .is_some_and(|n| {
                n.listed
                    .is_some_and(|k| Some(k) != Kind::from_mode(n.mode.into()))
            });
        if other {
            return trust::other_kind();
        }
        match self.wrong.contains(&(dir.0.inum, name.to_vec())) {
            true => trust::wrong_entry(),
            false => Evidence::default(),
        }
    }

    fn cut_off(&self, file: SubvolInum) -> Evidence {
        self.cut_offs(file).evidence(file)
    }

    fn unreached(&self) -> Result<Vec<u32>> {
        Ok(self.unreached.clone())
    }

    fn doubtful_names(&self, dir: SubvolInum) -> bool {
        self.nodes[&dir.inum].doubtful_names
    }

    fn readlink(&self, inum: SubvolInum, bi: &InodeUnpacked) -> Result<Vec<u8>> {
        unless(self.node(inum)?.fails, "reading file data")?;
        trust::link(self, (inum, bi))
    }

    fn memory(&self) -> u64 {
        self.memory
    }

    fn time(&self, _: u64) -> (i64, u32) {
        (1, 0)
    }
}

/// A file on a disk with @room bytes left, and what a write past them meets.
struct Limited {
    out: Box<dyn Out>,
    room: Rc<Cell<usize>>,
    full: io::ErrorKind,
}

impl Out for Limited {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let left = self.room.get().checked_sub(data.len());
        self.room.set(left.ok_or(self.full)?);
        self.out.write(data)
    }

    fn finish(self: Box<Self>) -> io::Result<File> {
        self.out.finish()
    }
}

/// The system, but that its new files are what the function in it gives.
pub struct Making<F>(pub F);

impl<F: Fn(BorrowedFd<'_>, &[u8]) -> io::Result<Box<dyn Out>>> Host for Making<F> {
    fn create(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Box<dyn Out>> {
        (self.0)(at, name)
    }
}

/// A disk with @room bytes left, and @full past them.
pub fn disk_with(room: usize, full: io::ErrorKind) -> impl Host {
    let room = Rc::new(Cell::new(room));
    Making(
        move |at: BorrowedFd<'_>, name: &[u8]| -> io::Result<Box<dyn Out>> {
            let out = System.create(at, name)?;
            let room = room.clone();
            Ok(Box::new(Limited { out, room, full }))
        },
    )
}

/// A disk that finds a name whichever its case is, and takes only UTF-8.
pub struct AppleLike;

impl AppleLike {
    /// The name in @at that @name leads to, if there is one; else itself.
    fn led_to(at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Vec<u8>> {
        let folded = |name: &[u8]| match std::str::from_utf8(name) {
            Ok(name) => Ok(name.to_lowercase()),
            Err(_) => Err(Errno::ILSEQ),
        };
        let want = folded(name)?;
        let how = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        for e in Dir::new(openat(at, ".", how, Mode::empty())?)? {
            let e = e?;
            let there = e.file_name().to_bytes();
            if folded(there)? == want {
                return Ok(there.to_vec());
            }
        }
        Ok(name.to_vec())
    }
}

impl Host for AppleLike {
    fn open_dir(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<OwnedFd> {
        System.open_dir(at, &Self::led_to(at, name)?)
    }

    fn make_dir(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
        System.make_dir(at, &Self::led_to(at, name)?)
    }

    fn create(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Box<dyn Out>> {
        System.create(at, &Self::led_to(at, name)?)
    }

    fn link(&self, target: &[u8], at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
        System.link(target, at, &Self::led_to(at, name)?)
    }

    fn rename(&self, at: BorrowedFd<'_>, from: &[u8], to: &[u8]) -> io::Result<()> {
        System.rename(at, &Self::led_to(at, from)?, &Self::led_to(at, to)?)
    }

    fn remove(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
        System.remove(at, &Self::led_to(at, name)?)
    }

    fn id(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Id> {
        System.id(at, &Self::led_to(at, name)?)
    }
}

/// A new path for an export of the test @name, removed at the end.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bcm-export-{}-{name}", std::process::id()));
        assert!(!dir.exists(), "{}", dir.display());
        Scratch(dir)
    }

    /// Every entry in it, a directory with a `/`, a link with where it leads, in
    /// order.
    pub fn holds(&self) -> Vec<String> {
        fn into(dir: &Path, at: &str, found: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten() {
                let e = e.unwrap();
                let path = format!("{at}{}", escape(e.file_name().as_bytes()));
                let kind = e.file_type().unwrap();
                if kind.is_dir() {
                    found.push(format!("{path}/"));
                    into(&e.path(), &format!("{path}/"), found);
                } else if kind.is_symlink() {
                    let to = std::fs::read_link(e.path()).unwrap();
                    found.push(format!("{path} -> {}", escape(to.as_os_str().as_bytes())));
                } else {
                    found.push(path);
                }
            }
        }
        let mut found = Vec::new();
        into(&self.0, "", &mut found);
        found.sort();
        found
    }

    pub fn read(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.0.join(path)).unwrap()
    }
}

impl Scratch {
    /// Every directory in it can be read and changed again.
    pub fn unlock(&self) {
        fn all(dir: &Path) {
            let _ = std::fs::set_permissions(dir, PermissionsExt::from_mode(0o700));
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    all(&e.path());
                }
            }
        }
        if self.0.is_dir() {
            all(&self.0);
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.unlock();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
