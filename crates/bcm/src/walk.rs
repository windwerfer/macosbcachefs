// SPDX-License-Identifier: GPL-2.0
//! The tree in an image: a path followed from the root, and every entry below
//! a directory.

use crate::doubt::Evidence;
use crate::report::Report;
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcm_core::error::{Class, Error, Result};
use bcm_core::listing::{Kind, join};
use bcm_core::names::{escape, escape_host, shorten};
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::path::Path;

/// An inode, and what it says.
pub type File<'a> = (SubvolInum, &'a InodeUnpacked);

/// An entry of a directory: its name, and the kind that the directory says it
/// has, if it does. Its inode, elsewhere in the image, says the same.
pub struct Listed {
    pub name: Vec<u8>,
    pub kind: Option<Kind>,
}

/// What the commands read of a filesystem: an Image, or a test's.
pub trait Tree {
    fn inode(&self, inum: SubvolInum) -> Result<InodeUnpacked>;

    /// @name in directory @dir, if it is there.
    fn lookup(
        &self,
        dir: SubvolInum,
        dir_u: &InodeUnpacked,
        name: &[u8],
    ) -> Result<Option<SubvolInum>>;

    /// What is in directory @dir, without `.` and `..`, in byte order of the
    /// names: all of it, or what is before the error that comes with it.
    fn readdir(&self, dir: SubvolInum, dir_u: &InodeUnpacked) -> (Vec<Listed>, Result<()>);

    /// The most one read() is asked for.
    fn piece(&self) -> u64;

    /// Whether what was read so far may be wrong: also sizes, then.
    fn damaged(&self) -> bool;

    /// Whether one of its disks was not given: what cannot be read may be there.
    fn disk_missing(&self) -> bool;

    /// @range of @file, from a multiple of piece() or one of its cuts(): all of
    /// it, or an error.
    fn read(&self, file: File<'_>, range: Range<u64>) -> Result<Vec<u8>>;

    /// Where @range of @file, which could not be read() at once, may be cut to
    /// get at what can be: between two cuts there is nothing more to gain. None
    /// if where its extents are cannot be read.
    fn cuts(&self, file: File<'_>, range: Range<u64>) -> Option<Vec<u64>>;

    /// Where the first data of @file at @from or after it is, if there is any: what
    /// is before it reads as zeroes. @from if that cannot be read.
    fn data_from(&self, file: File<'_>, from: u64) -> Option<u64>;

    /// Why @file cannot be trusted though all of it could be read.
    fn evidence(&self, file: File<'_>) -> Evidence;

    /// What there is against the entry @name of directory @dir: whether what it
    /// leads to knows of it (trust.rs).
    fn names_back(&self, dir: File<'_>, name: &[u8]) -> Evidence;

    /// Whether a change of the length of @file was cut off.
    fn cut_off(&self, file: SubvolInum) -> Evidence;

    /// Whether what the image says of the entries of @dir is damaged: some may
    /// be missing, or lead to something else.
    fn doubtful_names(&self, dir: SubvolInum) -> bool;

    /// The whole of @file, in pieces, to @sink.
    fn read_file(&self, file: File<'_>, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        pieces(file.1.bi_size, self.piece()).try_for_each(|range| sink(&self.read(file, range)?))
    }

    /// A symlink's target: all of it, or an error.
    fn readlink(&self, inum: SubvolInum, bi: &InodeUnpacked) -> Result<Vec<u8>>;

    /// Seconds and nanoseconds of @t, an inode time in the filesystem's units.
    fn time(&self, t: u64) -> (i64, u32);
}

/// The ranges of a file of @size bytes, each of @piece but the last.
pub fn pieces(size: u64, piece: u64) -> impl Iterator<Item = Range<u64>> {
    (0..size.div_ceil(piece)).map(move |i| i * piece..size.min((i + 1).saturating_mul(piece)))
}

/// @path of the image, for a message.
pub fn shown(path: &[Vec<u8>]) -> String {
    shorten(format!("/{}", escape(&path.join(&b'/'))))
}

/// @path of the host, for a message.
pub fn host_shown(path: &Path) -> String {
    shorten(escape_host(path))
}

pub fn mode(bi: &InodeUnpacked) -> u32 {
    bi.bi_mode.0.into()
}

/// @path's last name; the root's is empty.
pub fn leaf(path: &[Vec<u8>]) -> &[u8] {
    path.last().map_or(&[], Vec::as_slice)
}

/// Where a path leads.
pub struct Way {
    pub inum: SubvolInum,
    pub inode: InodeUnpacked,
    /// What there is against the entries on the way.
    pub entries: Evidence,
}

/// The inode @path names, from the root, whatever there is against the entries
/// on the way.
pub fn follow(img: &dyn Tree, path: &[Vec<u8>]) -> Result<Way> {
    let mut way = Way {
        inum: SubvolInum::ROOT,
        inode: img.inode(SubvolInum::ROOT)?,
        entries: Evidence::default(),
    };
    // after a wrong entry nobody knows what is there
    let none = |way: &Way, to: &[Vec<u8>], what: &str| match way.entries.refused() {
        Err(e) => of(to, e),
        Ok(()) => Error::new(Class::NotFound, format!("{}: {what}", shown(to))),
    };
    for (i, name) in path.iter().enumerate() {
        if Kind::from_mode(mode(&way.inode)) != Some(Kind::Dir) {
            return Err(none(&way, &path[..i], "not a directory"));
        }
        let dir = (way.inum, &way.inode);
        let inum = img
            .lookup(dir.0, dir.1, name)?
            .ok_or_else(|| none(&way, &path[..=i], "no such file or directory"))?;
        let inode = img.inode(inum)?;
        let entry = img.names_back(dir, name);
        way = Way {
            inum,
            inode,
            entries: way.entries.and(entry),
        };
    }
    Ok(way)
}

/// follow(), but an error if there is anything against an entry on the way.
pub fn resolve(img: &dyn Tree, path: &[Vec<u8>]) -> Result<(SubvolInum, InodeUnpacked)> {
    let way = follow(img, path)?;
    way.entries.refused().map_err(|e| of(path, e))?;
    Ok((way.inum, way.inode))
}

pub fn kind(bi: &InodeUnpacked) -> Result<Kind> {
    Kind::from_mode(mode(bi)).ok_or_else(|| {
        Error::new(
            Class::Read,
            format!("unknown file type, mode {:o}", mode(bi)),
        )
    })
}

/// @e, said of @path.
pub fn of(path: &[Vec<u8>], e: Error) -> Error {
    Error::new(e.class, format!("{}: {}", shown(path), e.msg))
}

/// An entry walk() came to.
#[derive(Clone)]
pub struct Entry {
    /// From the directory the walk started from.
    pub path: Vec<u8>,
    pub inum: SubvolInum,
    pub inode: InodeUnpacked,
    pub kind: Kind,
    /// The kind that its directory says it has.
    pub listed: Option<Kind>,
    /// What there is against the entry itself.
    pub entry: Evidence,
}

/// The entry @e, at @path, of directory @dir.
fn child(img: &dyn Tree, (dir, dir_u): File<'_>, e: &Listed, path: Vec<u8>) -> Result<Entry> {
    // @path would be that of something else
    if e.name.is_empty() || e.name.contains(&b'/') {
        let why = "its name is empty or has a `/` in it: the image is damaged";
        return Err(Error::new(Class::Read, why));
    }
    let inum = img
        .lookup(dir, dir_u, &e.name)?
        .ok_or_else(|| Error::new(Class::Read, "listed but not found"))?;
    let inode = img.inode(inum)?;
    Ok(Entry {
        path,
        inum,
        kind: kind(&inode)?,
        listed: e.kind,
        entry: img.names_back((dir, dir_u), &e.name),
        inode,
    })
}

/// The longest path of a directory that walk() enters, in bytes. The host does not
/// set it: Linux takes paths of 4096 at a time, a tree can be deeper.
const MAX_PATH: usize = 32_767;

/// Every entry below the directory @top, at path @at, given to @visit: depth
/// first in byte order. One that cannot be read, or that @visit cannot, is
/// noted in @report and the walk goes on; but there is none without @top. Each
/// directory is entered once: one reached twice is damage, not a reason to loop.
/// One with something against its entry, which is for @visit to say, is entered
/// last, and only if no other entry led to it.
/// The paths of deep ones would take memory by the square of the depth, so the
/// walk ends at MAX_PATH. The paths of the entries that could not be
/// read are given back.
pub fn walk(
    img: &dyn Tree,
    at: &[Vec<u8>],
    top: (SubvolInum, InodeUnpacked),
    recursive: bool,
    report: &mut Report<'_>,
    visit: &mut dyn FnMut(&Entry) -> Result<()>,
) -> Result<Vec<Vec<u8>>> {
    let mut unread = Vec::new();
    let mut seen = HashSet::from([(top.0.subvol, top.0.inum)]);
    let mut stack = vec![(Vec::new(), top.0, top.1)];
    let mut later = VecDeque::new();
    while let Some((dir_path, dir, dir_u)) = stack.pop().or_else(|| next(&mut later, &mut seen)) {
        let (entries, read) = img.readdir(dir, &dir_u);
        if dir_path.is_empty() && entries.is_empty() {
            return read.map(|()| unread).map_err(|e| of(at, e));
        }
        report.past_unread(&below(at, &dir_path), read, true)?;
        let mut subdirs = Vec::new();
        for listed in entries {
            let path = join(&dir_path, &listed.name);
            let shown = below(at, &path);
            let mut folder = false;
            let visited = child(img, (dir, &dir_u), &listed, path).and_then(|e| {
                folder = e.kind == Kind::Dir;
                if recursive && e.kind == Kind::Dir && e.path.len() > MAX_PATH {
                    return Err(Error::new(
                        Class::Read,
                        "a directory whose path is too long; \
                         neither it nor what is in it is given",
                    ));
                }
                visit(&e)?;
                if !recursive || e.kind != Kind::Dir {
                    return Ok(());
                }
                if e.entry.verdict().is_some() {
                    later.push_back(e);
                    return Ok(());
                }
                enter(&mut seen, &e)?;
                subdirs.push((e.path, e.inum, e.inode));
                Ok(())
            });
            if visited.is_err() {
                unread.push(join(&dir_path, &listed.name));
            }
            report.past_unread(&shown, visited, folder)?;
        }
        stack.extend(subdirs.into_iter().rev());
    }
    Ok(unread)
}

/// The next of the directories left for @later that is not @seen yet.
fn next(
    later: &mut VecDeque<Entry>,
    seen: &mut HashSet<(u32, u64)>,
) -> Option<(Vec<u8>, SubvolInum, InodeUnpacked)> {
    while let Some(e) = later.pop_front() {
        if enter(seen, &e).is_ok() {
            return Some((e.path, e.inum, e.inode));
        }
    }
    None
}

/// Refuses the directory @e if it is one of those @seen.
fn enter(seen: &mut HashSet<(u32, u64)>, e: &Entry) -> Result<()> {
    match seen.insert((e.inum.subvol, e.inum.inum)) {
        true => Ok(()),
        false => Err(Error::new(
            Class::Read,
            "a directory reached twice: the image is damaged",
        )),
    }
}

/// The path from the root of @rel, below the directory @at, whole and escaped.
pub fn below(at: &[Vec<u8>], rel: &[u8]) -> String {
    let mut path = at.to_vec();
    if !rel.is_empty() {
        path.extend(rel.split(|&b| b == b'/').map(<[u8]>::to_vec));
    }
    format!("/{}", escape(&path.join(&b'/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pieces_of_a_file_are_all_of_it() {
        for (size, want) in [
            (0, &[][..]),
            (1, &[(0, 1)]),
            (8, &[(0, 8)]),
            (17, &[(0, 8), (8, 16), (16, 17)]),
        ] {
            let got: Vec<_> = pieces(size, 8).map(|r| (r.start, r.end)).collect();
            assert_eq!(got, want);
        }
        let last = pieces(u64::MAX, 1 << 63).last();
        assert_eq!(last, Some(1 << 63..u64::MAX));
    }

    #[test]
    fn paths_are_shown_from_the_root() {
        let keep = [b"keep".to_vec()];
        for (at, rel, want) in [
            (&keep[..], &b""[..], "/keep"),
            (&keep[..], b"a/b c", "/keep/a/b c"),
            (&[], b"", "/"),
            (&[], b"x\n", "/x\\x0a"),
        ] {
            assert_eq!(below(at, rel), want);
        }
    }
}
