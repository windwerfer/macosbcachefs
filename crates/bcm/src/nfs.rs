// SPDX-License-Identifier: GPL-2.0
//! A filesystem as an NFS server shows it: version 3 (RFC 1813) with its MOUNT
//! protocol, read-only. A call goes in and its answer comes out; mount.rs has the
//! socket. What the image does not vouch for is an I/O error here: any part of a file
//! that is damaged or cannot be verified, and the end of a listing that may not be
//! all. An entry of a directory that leads to nothing, or may lead to the wrong file,
//! is there as a stand-in: a file that nobody can open.

use crate::report::Report;
use crate::walk::{File, Tree, kind, mode};
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcm_core::error::{self, Class, Error};
use bcm_core::listing::Kind;
use bcm_core::names::{escape, shorten};
use bcm_core::rpc::{AUTH_SYS, Call, NoCall, Reader, Refusal, Writer};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

const PROGRAM: u32 = 100_003;
const MOUNT_PROGRAM: u32 = 100_005;
const VERSION: u32 = 3;

/// The most bytes of a call. The largest that is not refused anyway has a handle and a
/// name; writes are announced with at most WRITE bytes.
pub const MAX_CALL: usize = 64 << 10;
const WRITE: u32 = 32 << 10;
/// The most bytes that one READ gives.
pub const MAX_READ: u32 = 1 << 20;
/// The size of READDIR's answers that is asked for.
const LISTING: u32 = 32 << 10;
/// The longest name bcachefs has.
const MAX_NAME: u32 = 512;
/// The longest name or path in a call that is looked at.
const MAX_PATH: usize = 1024;
const MAX_HANDLE: usize = 64;
/// The longest target of a symlink that macOS's client gives whole. Of a longer one it
/// gives the first 1023 bytes and no error: nfs3_readlink_rpc() in nfs_vnops.c cuts at
/// NFS_MAXPATHLEN, 1024, less one (apple-oss-distributions/NFS, NFS-327.140.2).
const MAX_TARGET: usize = 1023;

/// How many listings of directories, and pieces of files, are kept: a client asks
/// for them bit by bit, some at a time.
const LISTINGS: usize = 4;
const PIECES: usize = 4;
/// The most memory that one of those listings takes, in bytes: some millions of names.
const MAX_LISTING: u64 = 256 << 20;
/// The most files, or names, of which is kept what became of them. Once that many files
/// were refused no other is opened: it may be one that was, and is not kept.
const MAX_KNOWN: usize = 1 << 16;
/// The most inodes kept.
const MAX_INODES: usize = 1 << 13;

/// nfsstat3; mountstat3 has the same numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NoEntry = 2,
    Io = 5,
    Access = 13,
    NotDir = 20,
    IsDir = 21,
    Invalid = 22,
    ReadOnly = 30,
    NameTooLong = 63,
    BadHandle = 10_001,
    BadCookie = 10_003,
    TooSmall = 10_005,
}

/// Why a call gets no result.
enum No {
    Status(Status),
    Refused(Refusal),
}

impl From<Status> for No {
    fn from(s: Status) -> Self {
        No::Status(s)
    }
}

type Answer<T> = std::result::Result<T, No>;

/// @arg, if the call had it.
fn arg<T>(arg: Option<T>) -> Answer<T> {
    arg.ok_or(No::Refused(Refusal::Garbage))
}

/// The procedures that change something, and how many words after the status their
/// failure has: attributes, which are optional and left out.
const WRITES: [(u32, usize); 11] = [
    (2, 2),  // SETATTR
    (7, 2),  // WRITE
    (8, 2),  // CREATE
    (9, 2),  // MKDIR
    (10, 2), // SYMLINK
    (11, 2), // MKNOD
    (12, 2), // REMOVE
    (13, 2), // RMDIR
    (14, 4), // RENAME
    (15, 3), // LINK
    (21, 2), // COMMIT
];

/// What ACCESS asks for, a bit each. Any other is a change.
const READ: u32 = 1;
const LOOKUP: u32 = 2;
const EXECUTE: u32 = 0x20;

/// The files of the mount belong to the user it is for, whoever they belong to in the
/// image, and nobody else gets any.
#[derive(Clone, Copy)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

/// Stands for an entry that is in the image but leads to nothing that can be trusted.
/// Were its look-up refused, macOS's `ls`, `find` and `cp -R` would leave it out without
/// a word (docs/pitfalls.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StandIn {
    /// Its file number.
    id: u64,
}

/// In the number of each stand-in, and so never 0, which would hide the name.
const STAND_IN: u64 = 1 << 63;

/// The size of a stand-in, which has no data. Not 0: tar does not open an empty file, and
/// would store it as if it were right (write_entry() in libarchive's tar/write.c).
const STAND_IN_SIZE: u64 = 1;

/// What a handle is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handle {
    File(SubvolInum),
    StandIn(StandIn),
}

/// What an entry of a directory leads to.
type Lead = std::result::Result<(SubvolInum, InodeUnpacked), StandIn>;

/// What a client is told of a file (fattr3), but for what is the same for all.
struct Shown {
    kind: Kind,
    mode: u32,
    links: u32,
    size: u64,
    used: u64,
    id: u64,
    /// Read, changed, and its inode changed.
    times: [(u32, u32); 3],
}

/// What a directory holds, as it is given.
struct Listing {
    names: Vec<Vec<u8>>,
    /// The same if the names are.
    verifier: u64,
    /// Why there may be more.
    incomplete: Option<String>,
}

/// How much of an answer to READDIR may still be written, in bytes.
struct Room {
    /// Of names and what belongs to them, without attributes and handles.
    names: usize,
    all: usize,
}

pub struct Server<'a, 'e> {
    img: &'a dyn Tree,
    report: &'a mut Report<'e>,
    owner: Owner,
    /// In every handle: one of another server, or an invented one, is none.
    secret: [u8; 16],
    /// Whether the image is known to be damaged: then more counts against a file.
    damaged: bool,
    /// The files with nothing against them.
    good: HashSet<SubvolInum>,
    /// The files and directories that were refused.
    bad: HashSet<SubvolInum>,
    /// The names in directories of which that was said, and the files with a note.
    bad_names: HashSet<(SubvolInum, Vec<u8>)>,
    noted: HashSet<SubvolInum>,
    /// The most kept of each of these.
    max_known: usize,
    max_listing: u64,
    /// As the image has them: almost every call needs that of its file.
    inodes: HashMap<SubvolInum, InodeUnpacked>,
    listings: VecDeque<(SubvolInum, Rc<Listing>)>,
    pieces: VecDeque<(SubvolInum, u64, Rc<Vec<u8>>)>,
    unmounted: bool,
}

impl<'a, 'e> Server<'a, 'e> {
    pub fn new(
        img: &'a dyn Tree,
        owner: Owner,
        secret: [u8; 16],
        report: &'a mut Report<'e>,
    ) -> Self {
        Server {
            img,
            report,
            owner,
            secret,
            damaged: false,
            good: HashSet::new(),
            bad: HashSet::new(),
            bad_names: HashSet::new(),
            noted: HashSet::new(),
            max_known: MAX_KNOWN,
            max_listing: MAX_LISTING,
            inodes: HashMap::new(),
            listings: VecDeque::new(),
            pieces: VecDeque::new(),
            unmounted: false,
        }
    }

    /// Whether the client said that it unmounted.
    pub fn unmounted(&self) -> bool {
        self.unmounted
    }

    /// The answer to the message @call; None if it is no call and the connection is
    /// better closed.
    pub fn answer(&mut self, call: &[u8]) -> Option<Vec<u8>> {
        let call = match Call::parse(call) {
            Ok(call) => call,
            Err(NoCall::Denied(answer)) => return Some(answer),
            Err(NoCall::Noise) => return None,
        };
        let result = match call.program {
            PROGRAM if call.version != VERSION => Err(Refusal::Version(VERSION)),
            PROGRAM => self.nfs(&call),
            MOUNT_PROGRAM => self.mount(&call),
            _ => Err(Refusal::NoProgram),
        };
        Some(call.reply(result))
    }

    /// root is the kernel itself, or could read the image anyway.
    fn allowed(&self, call: &Call<'_>) -> bool {
        call.uid
            .is_some_and(|uid| uid == self.owner.uid || uid == 0)
    }

    /// The MOUNT protocol: the one path that can be mounted is `/`.
    fn mount(&mut self, call: &Call<'_>) -> Result<Writer, Refusal> {
        let (mut args, mut out) = (call.args, Writer::default());
        match call.procedure {
            // macOS says version 1 for it, whatever it mounted with
            0 | 3 | 4 if call.version <= VERSION => {
                self.unmounted |= call.procedure != 0 && self.allowed(call);
            }
            _ if call.version != VERSION => return Err(Refusal::Version(VERSION)),
            1 => {
                let path = args.opaque(MAX_PATH).ok_or(Refusal::Garbage)?;
                let status = match path {
                    _ if !self.allowed(call) => Some(Status::Access),
                    b"/" => None,
                    _ => Some(Status::NoEntry),
                };
                out.u32(status.map_or(0, |s| s as u32));
                if status.is_none() {
                    out.opaque(&self.handle(Handle::File(SubvolInum::ROOT)));
                    // the ways to say who is calling: one
                    out.u32(1);
                    out.u32(AUTH_SYS);
                }
            }
            // who mounted it, and what can be mounted: not said
            2 | 5 => out.bool(false),
            _ => return Err(Refusal::NoProcedure),
        }
        Ok(out)
    }

    fn nfs(&mut self, call: &Call<'_>) -> Result<Writer, Refusal> {
        let n = call.procedure;
        let mut out = Writer::default();
        if n == 0 {
            return Ok(out);
        }
        // what a failure has after its status, all of it optional and left out
        let write = WRITES.iter().find(|w| w.0 == n);
        let absent = write.map_or(usize::from(n != 1), |w| w.1);
        let result: Answer<Writer> = match write {
            _ if !self.allowed(call) => Err(Status::Access.into()),
            Some(_) => Err(Status::ReadOnly.into()),
            None => self.read_only(n, call.args),
        };
        match result {
            Ok(result) => {
                out.u32(0);
                out.append(&result);
            }
            Err(No::Status(s)) => {
                out.u32(s as u32);
                (0..absent).for_each(|_| out.bool(false));
            }
            Err(No::Refused(r)) => return Err(r),
        }
        Ok(out)
    }

    /// The result of the procedure @n, one that changes nothing.
    fn read_only(&mut self, n: u32, mut args: Reader<'_>) -> Answer<Writer> {
        if !matches!(n, 1..=20) {
            return Err(No::Refused(Refusal::NoProcedure));
        }
        let mut out = Writer::default();
        let inum = match self.of_handle(arg(args.opaque(MAX_HANDLE))?)? {
            Handle::File(inum) => inum,
            Handle::StandIn(it) if n == 1 => {
                self.stand_in_attributes(it, &mut out);
                return Ok(out);
            }
            // why was said when its entry was met
            Handle::StandIn(_) => return Err(Status::Io.into()),
        };
        let bi = self.inode(inum)?;
        let file = (inum, &bi);
        match n {
            1 => self.attributes(file, &mut out)?,
            3 => self.lookup(file, arg(args.opaque(MAX_PATH))?, &mut out)?,
            4 => self.access(file, arg(args.u32())?, &mut out)?,
            5 => self.readlink(file, &mut out)?,
            6 => {
                let (offset, count) = (arg(args.u64())?, arg(args.u32())?);
                self.read(file, offset, count, &mut out)?;
            }
            16 | 17 => {
                let cookie = arg(args.u64())?;
                let verifier = arg(args.u64())?;
                let names = arg(args.u32())?;
                let all = if n == 17 { arg(args.u32())? } else { names };
                let room = Room {
                    names: names as usize,
                    all: all.min(MAX_READ) as usize,
                };
                self.readdir(file, (cookie, verifier), n == 17, room, &mut out)?;
            }
            18 => {
                self.optional_attributes(file, &mut out)?;
                // bytes and files, each: all, free, and free for this user; none is free
                (0..6).for_each(|_| out.u64(0));
                // it can change at any time
                out.u32(0);
            }
            19 => {
                self.optional_attributes(file, &mut out)?;
                filesystem(&mut out);
            }
            20 => {
                self.optional_attributes(file, &mut out)?;
                out.u32(u32::MAX);
                out.u32(MAX_NAME);
                // longer names are errors, owners are fixed, case counts and is kept
                for yes in [true, true, false, true] {
                    out.bool(yes);
                }
            }
            _ => return Err(No::Refused(Refusal::NoProcedure)),
        }
        Ok(out)
    }

    /// The handle of @of: 28 bytes for a file and 24 for a stand-in, of the 64 that there
    /// can be. So none is both.
    fn handle(&self, of: Handle) -> Vec<u8> {
        let mut handle = self.secret.to_vec();
        match of {
            Handle::File(inum) => {
                handle.extend(inum.subvol.to_be_bytes());
                handle.extend(inum.inum.to_be_bytes());
            }
            Handle::StandIn(it) => handle.extend(it.id.to_be_bytes()),
        }
        handle
    }

    /// What handle() was given, if @handle is one of ours.
    fn of_handle(&self, handle: &[u8]) -> Result<Handle, Status> {
        let of = handle.strip_prefix(&self.secret[..]);
        let of = of.ok_or(Status::BadHandle)?;
        if let Ok(id) = <[u8; 8]>::try_from(of) {
            let id = u64::from_be_bytes(id);
            return match id & STAND_IN {
                0 => Err(Status::BadHandle),
                _ => Ok(Handle::StandIn(StandIn { id })),
            };
        }
        let mut parts = Reader::new(of);
        match (parts.fixed(), parts.fixed(), parts.fixed::<1>()) {
            (Some(subvol), Some(inum), None) => Ok(Handle::File(SubvolInum {
                subvol: u32::from_be_bytes(subvol),
                inum: u64::from_be_bytes(inum),
            })),
            _ => Err(Status::BadHandle),
        }
    }

    /// @inum, or a @name in it, is not given for @why: said once.
    fn refuse(&mut self, inum: SubvolInum, name: Option<&[u8]>, why: &str) -> Status {
        if name.is_none() {
            self.good.remove(&inum);
        }
        if let Some(what) = self.unsaid(inum, name) {
            self.report.unread(&what, why);
        }
        Status::Io
    }

    /// What a message calls @inum, or a @name in it, if none was refused of it yet.
    fn unsaid(&mut self, inum: SubvolInum, name: Option<&[u8]>) -> Option<String> {
        let max = self.max_known;
        let new = match name {
            Some(name) => add(&mut self.bad_names, (inum, name.to_vec()), max),
            None => add(&mut self.bad, inum, max),
        };
        if new && name.is_none() && self.bad.len() == max {
            self.report.say(format_args!(
                "{max} files and folders were refused: from here on only files that are known to \
                 be good are opened"
            ));
        }
        new.then(|| called(inum, name))
    }

    fn inode(&mut self, inum: SubvolInum) -> Result<InodeUnpacked, Status> {
        if let Some(bi) = self.inodes.get(&inum) {
            return Ok(*bi);
        }
        let img = self.img;
        let read = img.inode(inum);
        let bi = read.map_err(|e| self.refuse(inum, None, &e.msg))?;
        self.keep(inum, bi);
        Ok(bi)
    }

    /// Only the inode: what there is against its file is asked for each time.
    fn keep(&mut self, inum: SubvolInum, bi: InodeUnpacked) {
        if self.inodes.len() >= MAX_INODES {
            self.inodes.clear();
        }
        self.inodes.insert(inum, bi);
    }

    /// What @file is, unless that or its attributes may be wrong.
    fn known(&self, (inum, bi): File<'_>) -> error::Result<Kind> {
        let kind = kind(bi)?;
        if let Some(doubt) = self.img.cut_off(inum).damage {
            return Err(Error::new(Class::Read, doubt.why));
        }
        // macOS's sizes have a sign
        match i64::try_from(bi.bi_size) {
            Ok(_) => Ok(kind),
            Err(_) => Err(Error::new(Class::Read, "its size cannot be right")),
        }
    }

    /// The attributes of @file, unless they may be wrong.
    fn attributes(&mut self, file: File<'_>, out: &mut Writer) -> Result<(), Status> {
        let (inum, bi) = file;
        let known = self.known(file);
        let kind = known.map_err(|e| self.refuse(inum, None, &e.msg))?;
        let shown = Shown {
            kind,
            // as an export: no setuid, setgid or sticky bit
            mode: mode(bi) & 0o777,
            links: bi.nlink(),
            size: bi.bi_size,
            used: bi.bi_sectors.saturating_mul(512),
            id: file_id(inum),
            times: [bi.bi_atime, bi.bi_mtime, bi.bi_ctime].map(|t| {
                let (sec, nsec) = self.img.time(t);
                // NFS has no time before 1970, nor after 2106
                (sec.clamp(0, u32::MAX.into()) as u32, nsec)
            }),
        };
        self.show(&shown, out);
        Ok(())
    }

    /// The attributes of @it: a file without rights and of no known time. The mode is only
    /// to be seen; that it cannot be opened is up to access().
    fn stand_in_attributes(&self, it: StandIn, out: &mut Writer) {
        let shown = Shown {
            kind: Kind::File,
            mode: 0,
            links: 1,
            size: STAND_IN_SIZE,
            used: 0,
            id: it.id,
            times: [(0, 0); 3],
        };
        self.show(&shown, out);
    }

    fn show(&self, file: &Shown, out: &mut Writer) {
        out.u32(match file.kind {
            Kind::File => 1,
            Kind::Dir => 2,
            Kind::Block => 3,
            Kind::Char => 4,
            Kind::Symlink => 5,
            Kind::Socket => 6,
            Kind::Fifo => 7,
        });
        for v in [file.mode, file.links, self.owner.uid, self.owner.gid] {
            out.u32(v);
        }
        out.u64(file.size);
        out.u64(file.used);
        // which device it is: not told, none can be opened
        out.u64(0);
        // one filesystem
        out.u64(0);
        out.u64(file.id);
        for (sec, nsec) in file.times {
            out.u32(sec);
            out.u32(nsec);
        }
    }

    /// attributes(), where they could be left out (post_op_attr).
    fn optional_attributes(&mut self, file: File<'_>, out: &mut Writer) -> Result<(), Status> {
        out.bool(true);
        self.attributes(file, out)
    }

    /// optional_attributes() of what @lead leads to.
    fn attributes_of(&mut self, lead: &Lead, out: &mut Writer) -> Result<(), Status> {
        match lead {
            Ok((inum, bi)) => self.optional_attributes((*inum, bi), out),
            Err(it) => {
                out.bool(true);
                self.stand_in_attributes(*it, out);
                Ok(())
            }
        }
    }

    fn handle_of(&self, lead: &Lead) -> Vec<u8> {
        self.handle(match lead {
            Ok((inum, _)) => Handle::File(*inum),
            Err(it) => Handle::StandIn(*it),
        })
    }

    /// Where @name of directory @dir leads, if it is there. An error if that cannot be told.
    fn entry(&mut self, dir: File<'_>, name: &[u8]) -> Result<Option<Lead>, Status> {
        let found = self.img.lookup(dir.0, dir.1, name);
        let there = match &found {
            Ok(Some(_)) => true,
            // an entry in the wrong place is only in the listing. macOS keeps a "not found", and
            // would leave it out of the listing that it asks for later
            Ok(None) | Err(_) => self.lists(dir, name),
        };
        match found {
            found if there => Ok(Some(self.lead(dir, name, found))),
            Ok(_) => Ok(None),
            Err(e) => Err(self.refuse(dir.0, Some(name), &e.msg)),
        }
    }

    /// Whether @name is in the listing of @dir.
    fn lists(&mut self, dir: File<'_>, name: &[u8]) -> bool {
        let listing = self.listing(dir);
        let found = listing.names.binary_search_by(|n| n.as_slice().cmp(name));
        found.is_ok()
    }

    /// Where @name leads, an entry that @dir has, after a look-up that @found this.
    fn lead(
        &mut self,
        dir: File<'_>,
        name: &[u8],
        found: error::Result<Option<SubvolInum>>,
    ) -> Lead {
        let read = found.and_then(|inum| {
            let inum = inum.ok_or_else(|| Error::new(Class::Read, "listed but not found"))?;
            let bi = self.img.inode(inum)?;
            self.known((inum, &bi))?;
            self.img.names_back(dir, name).refused()?;
            Ok((inum, bi))
        });
        match read {
            Ok((inum, bi)) => {
                self.keep(inum, bi);
                Ok((inum, bi))
            }
            Err(e) => {
                self.refuse(dir.0, Some(name), &e.msg);
                Err(self.stand_in(dir.0, name))
            }
        }
    }

    /// The same each time for @name of @dir, and no image can choose it.
    fn stand_in(&self, dir: SubvolInum, name: &[u8]) -> StandIn {
        let mut hash = DefaultHasher::new();
        (self.secret, dir.subvol, dir.inum, name).hash(&mut hash);
        StandIn {
            id: hash.finish() | STAND_IN,
        }
    }

    fn lookup(&mut self, dir: File<'_>, name: &[u8], out: &mut Writer) -> Result<(), Status> {
        if !dir.1.is_dir() {
            return Err(Status::NotDir);
        }
        let lead = match name {
            b"." => Ok((dir.0, *dir.1)),
            // macOS knows the way up and never asks (nfs_vnop_lookup())
            b".." => return Err(Status::Invalid),
            // the engine is not asked for what no entry can be
            _ if !can_be_given(name) => return Err(Status::NoEntry),
            _ => self.entry(dir, name)?.ok_or(Status::NoEntry)?,
        };
        out.opaque(&self.handle_of(&lead));
        self.attributes_of(&lead, out)?;
        self.optional_attributes(dir, out)
    }

    /// The mode decides nothing: its user can read the image itself. This is what macOS
    /// asks when a file is opened, so one that is not to be trusted fails here.
    fn access(&mut self, file: File<'_>, asked: u32, out: &mut Writer) -> Result<(), Status> {
        let may = match kind(file.1) {
            Ok(Kind::Dir) => READ | LOOKUP,
            Ok(Kind::File) => {
                self.trusted(file)?;
                let run = mode(file.1) & 0o111 != 0;
                if run { READ | EXECUTE } else { READ }
            }
            _ => READ,
        };
        self.optional_attributes(file, out)?;
        out.u32(asked & may);
        Ok(())
    }

    /// An error if there is anything against @file. A read can find more, so also to be
    /// asked after it.
    fn trusted(&mut self, (inum, bi): File<'_>) -> Result<(), Status> {
        let img = self.img;
        if !self.damaged && img.damaged() {
            self.damaged = true;
            self.good.clear();
        }
        if self.good.contains(&inum) {
            return Ok(());
        }
        if self.bad.contains(&inum) || self.bad.len() >= self.max_known {
            return Err(Status::Io);
        }
        let evidence = img.evidence((inum, bi));
        let refused = evidence.refused();
        refused.map_err(|e| self.refuse(inum, None, &e.msg))?;
        if let Some(why) = evidence.noted
            && add(&mut self.noted, inum, self.max_known)
        {
            self.report.noted_unread(&called(inum, None), why);
        }
        if self.good.len() >= self.max_known {
            self.good.clear();
        }
        self.good.insert(inum);
        Ok(())
    }

    fn readlink(&mut self, link: File<'_>, out: &mut Writer) -> Result<(), Status> {
        if !matches!(kind(link.1), Ok(Kind::Symlink)) {
            return Err(Status::Invalid);
        }
        let img = self.img;
        let target = img.readlink(link.0, link.1);
        let target = target.map_err(|e| self.refuse(link.0, None, &e.msg))?;
        if target.len() > MAX_TARGET {
            if let Some(what) = self.unsaid(link.0, None) {
                let len = target.len();
                let why = format!(
                    "a symlink to a path of {len} bytes, of which macOS would give only {MAX_TARGET}"
                );
                self.report.refused_name(&what, why);
            }
            return Err(Status::NameTooLong);
        }
        self.optional_attributes(link, out)?;
        out.opaque(&target);
        Ok(())
    }

    fn read(
        &mut self,
        file: File<'_>,
        offset: u64,
        count: u32,
        out: &mut Writer,
    ) -> Result<(), Status> {
        match kind(file.1) {
            Ok(Kind::File) => {}
            Ok(Kind::Dir) => return Err(Status::IsDir),
            _ => return Err(Status::Invalid),
        }
        self.trusted(file)?;
        let size = file.1.bi_size;
        let end = offset.saturating_add(count.min(MAX_READ).into()).min(size);
        let mut data = Vec::new();
        let mut at = offset;
        while at < end {
            let start = at - at % self.img.piece();
            let piece = self.piece(file, start)?;
            let have = piece.get((at - start) as usize..).unwrap_or_default();
            let have = &have[..have.len().min((end - at) as usize)];
            if have.is_empty() {
                return Err(self.refuse(file.0, None, "less could be read than there is"));
            }
            data.extend_from_slice(have);
            at += have.len() as u64;
        }
        self.trusted(file)?;
        self.optional_attributes(file, out)?;
        // at most MAX_READ
        out.u32(data.len() as u32);
        out.bool(end >= size);
        out.opaque(&data);
        Ok(())
    }

    /// The piece of @file at @start, a multiple of piece() before its end.
    fn piece(&mut self, file: File<'_>, start: u64) -> Result<Rc<Vec<u8>>, Status> {
        let same = |p: &&(SubvolInum, u64, _)| (p.0, p.1) == (file.0, start);
        if let Some((_, _, piece)) = self.pieces.iter().find(same) {
            return Ok(piece.clone());
        }
        let img = self.img;
        let end = start.saturating_add(img.piece()).min(file.1.bi_size);
        let piece = img.read(file, start..end);
        let piece = Rc::new(piece.map_err(|e| self.refuse(file.0, None, &e.msg))?);
        self.pieces.truncate(PIECES - 1);
        self.pieces.push_front((file.0, start, piece.clone()));
        Ok(piece)
    }

    /// What is in directory @dir. Its order is that of its names, so that a place in it
    /// stays the same when it is read again.
    fn listing(&mut self, dir: File<'_>) -> Rc<Listing> {
        if let Some((_, listing)) = self.listings.iter().find(|l| l.0 == dir.0) {
            return listing.clone();
        }
        let (mut entries, read) = self.img.readdir_within(dir.0, dir.1, self.max_listing);
        let all = entries.len();
        entries.retain(|e| can_be_given(&e.name));
        let incomplete = match read {
            Err(e) => Some(e.msg),
            Ok(()) if entries.len() < all => {
                Some("a name in it is empty or has a `/` in it: the image is damaged".into())
            }
            Ok(()) if self.img.doubtful_names(dir.0) => {
                Some("the index of its names is damaged: some may be missing".into())
            }
            Ok(()) => None,
        };
        let names: Vec<_> = entries.into_iter().map(|e| e.name).collect();
        let mut hash = DefaultHasher::new();
        names.hash(&mut hash);
        let listing = Rc::new(Listing {
            names,
            verifier: hash.finish(),
            incomplete,
        });
        self.listings.truncate(LISTINGS - 1);
        self.listings.push_front((dir.0, listing.clone()));
        listing
    }

    /// The entries of @dir from @cookie on, the number of those that the client has; `.` and
    /// `..` are the first two. If there may be more than are known, that they
    /// end is not said, and asking for more is an error. So it is if the client has the
    /// @verifier of other names, as a listing that is read again can miss some: the number
    /// would lead to the wrong one.
    fn readdir(
        &mut self,
        dir: File<'_>,
        (cookie, verifier): (u64, u64),
        plus: bool,
        mut room: Room,
        out: &mut Writer,
    ) -> Result<(), Status> {
        if !dir.1.is_dir() {
            return Err(Status::NotDir);
        }
        let listing = self.listing(dir);
        if cookie != 0 && verifier != listing.verifier {
            // not BadCookie: macOS takes that for the end of the directory, without an error
            // (nfs_vnop_readdir() in nfs_vnops.c)
            let why = "its names are not the same when they are read again";
            return Err(self.refuse(dir.0, None, why));
        }
        let own = [&b"."[..], b".."];
        let all = own.len() + listing.names.len();
        let first = usize::try_from(cookie).ok().filter(|&c| c <= all);
        let first = first.ok_or(Status::BadCookie)?;
        if let Some(why) = listing.incomplete.as_deref().filter(|_| first == all) {
            return Err(self.refuse(dir.0, None, why));
        }
        self.optional_attributes(dir, out)?;
        out.u64(listing.verifier);
        // the status, no more entries, and whether that was the last
        room.all = room.all.saturating_sub(4 + out.len() + 8);
        let names = own
            .into_iter()
            .chain(listing.names.iter().map(Vec::as_slice));
        let mut given = first;
        for name in names.skip(first) {
            let entry = self.dir_entry(dir, name, given as u64 + 1, plus);
            // an answer without any would be asked for again and again
            if !room.take(&entry, name) {
                if given == first {
                    return Err(Status::TooSmall);
                }
                break;
            }
            out.append(&entry);
            given += 1;
        }
        out.bool(false);
        out.bool(given == all && listing.incomplete.is_none());
        Ok(())
    }

    /// The entry @name of @dir, numbered @cookie, as READDIR gives it, or READDIRPLUS.
    fn dir_entry(&mut self, dir: File<'_>, name: &[u8], cookie: u64, plus: bool) -> Writer {
        // `.` and `..`: macOS knows where they lead. Both get the number of @dir: that of
        // the one above would have to be looked for
        let own = matches!(name, b"." | b"..");
        let lead = (!own).then(|| {
            let found = self.img.lookup(dir.0, dir.1, name);
            self.lead(dir, name, found)
        });
        let mut out = Writer::default();
        out.bool(true);
        out.u64(match &lead {
            None => file_id(dir.0),
            Some(Ok((inum, _))) => file_id(*inum),
            Some(Err(it)) => it.id,
        });
        out.opaque(name);
        out.u64(cookie);
        if plus {
            let mut more = Writer::default();
            match lead {
                Some(lead) if self.attributes_of(&lead, &mut more).is_ok() => {
                    out.append(&more);
                    out.bool(true);
                    out.opaque(&self.handle_of(&lead));
                }
                // neither attributes nor a handle
                _ => (0..2).for_each(|_| out.bool(false)),
            }
        }
        out
    }
}

impl Room {
    /// Whether @entry, of @name, still fits; then it is taken.
    fn take(&mut self, entry: &Writer, name: &[u8]) -> bool {
        // its number, its length, its cookie, and that it is there
        let of_name = name.len().next_multiple_of(4) + 8 + 4 + 8 + 4;
        let names = self.names.checked_sub(of_name);
        let all = self.all.checked_sub(entry.len());
        let (Some(names), Some(all)) = (names, all) else {
            return false;
        };
        *self = Room { names, all };
        true
    }
}

/// Whether @new was not in @to, and is now: there is room for @max.
fn add<T: Eq + Hash>(to: &mut HashSet<T>, new: T, max: usize) -> bool {
    to.len() < max && to.insert(new)
}

/// What a message calls @inum, or a @name in it.
fn called(inum: SubvolInum, name: Option<&[u8]>) -> String {
    let SubvolInum { subvol, inum } = inum;
    shorten(match name {
        Some(name) => format!("{} in the folder {subvol}:{inum}", escape(name)),
        None => format!("inode {subvol}:{inum}"),
    })
}

/// Whether an entry can have this @name for a client. macOS drops one with a `/`
/// without a word.
fn can_be_given(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.iter().any(|b| matches!(b, b'/' | 0))
}

/// The number of a file as the client sees it. A snapshot has the inode numbers of what
/// it was taken of, but to a client two files with one number are one file, or a
/// folder that holds itself. The numbers of one subvolume differ in their low bits,
/// and the highest for the CPU that made them; the product changes those between. An
/// invented number could give 0, which would hide the name: it gets a stand-in's bit.
fn file_id(inum: SubvolInum) -> u64 {
    // 2^64 divided by the golden ratio: odd, its bits evenly mixed
    const MIX: u64 = 0x9e37_79b9_7f4a_7c15;
    let subvol = u64::from(inum.subvol.wrapping_sub(SubvolInum::ROOT.subvol));
    match inum.inum ^ subvol.wrapping_mul(MIX) {
        0 => STAND_IN,
        id => id,
    }
}

/// FSINFO without the attributes before it.
fn filesystem(out: &mut Writer) {
    // reads and writes: the most, the best, and what it should be a multiple of
    for v in [MAX_READ, MAX_READ, 4096, WRITE, WRITE, 4096, LISTING] {
        out.u32(v);
    }
    out.u64(i64::MAX as u64);
    // times are exact to a nanosecond
    out.u32(0);
    out.u32(1);
    // it has symlinks (2), and PATHCONF says the same of all files (8)
    out.u32(2 | 8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ended;
    use crate::test_tree::{PIECE, TestTree};

    const SECRET: [u8; 16] = [7; 16];
    const UID: u32 = 501;

    /// A client that speaks to a server without a socket between them.
    struct Client<'a, 'e> {
        server: Server<'a, 'e>,
        uid: Option<u32>,
        /// That of the last listing.
        verifier: u64,
    }

    /// What @test does with a server of @img: the exit code, and what was said.
    fn served(img: &TestTree, test: impl FnOnce(&mut Client<'_, '_>)) -> (i32, String) {
        ended(|report| {
            let owner = Owner { uid: UID, gid: 20 };
            let server = Server::new(img, owner, SECRET, report);
            let uid = Some(UID);
            test(&mut Client {
                server,
                uid,
                verifier: 0,
            });
            Ok(())
        })
    }

    /// Arguments: words, and handles or names.
    #[derive(Clone, Copy)]
    enum Arg<'b> {
        N(u32),
        Long(u64),
        Bytes(&'b [u8]),
    }
    use Arg::{Bytes, Long, N};

    fn written(args: &[Arg<'_>]) -> Vec<u8> {
        let mut w = Writer::default();
        for a in args {
            match a {
                N(v) => w.u32(*v),
                Long(v) => w.u64(*v),
                Bytes(b) => w.opaque(b),
            }
        }
        w.into_bytes()
    }

    /// The attributes that the tests look at.
    #[derive(Debug, PartialEq)]
    struct Attributes {
        kind: u32,
        mode: u32,
        uid: u32,
        size: u64,
        id: u64,
        times: [u64; 3],
    }

    fn attributes(r: &mut Reader<'_>) -> Attributes {
        let (kind, mode) = (r.u32().unwrap(), r.u32().unwrap());
        let [_links, uid, _gid] = [0; 3].map(|_| r.u32().unwrap());
        let [size, _used, _device, _fs, id] = [0; 5].map(|_| r.u64().unwrap());
        let times = [0; 3].map(|_| r.u64().unwrap());
        Attributes {
            kind,
            mode,
            uid,
            size,
            id,
            times,
        }
    }

    /// attributes() that could be left out, and are not.
    fn given(r: &mut Reader<'_>) -> Attributes {
        assert_eq!(r.u32(), Some(1));
        attributes(r)
    }

    /// An entry of a directory: its name, cookie, and handle.
    type Entry = (Vec<u8>, u64, Option<Vec<u8>>);

    impl Client<'_, '_> {
        /// The answer to a call with the arguments @args: how it was accepted, and the rest.
        fn call(&mut self, (program, version, n): (u32, u32, u32), args: &[u8]) -> (u32, Vec<u8>) {
            let mut message = written(&[N(9), N(0), N(2), N(program), N(version), N(n)]);
            let user = self.uid.map(|uid| {
                let user = [N(0), Bytes(b"a-mac"), N(uid), N(20), N(0)];
                [N(AUTH_SYS), Bytes(&written(&user))].map(|a| written(&[a]))
            });
            let user = user.map_or(written(&[N(0), N(0)]), |u| u.concat());
            message.extend(user);
            message.extend(written(&[N(0), N(0)]));
            message.extend(args);
            let answer = self.server.answer(&message).unwrap();
            let mut r = Reader::new(&answer);
            let head = [0; 5].map(|_| r.u32().unwrap());
            assert_eq!(head, [9, 1, 0, 0, 0]);
            let accepted = r.u32().unwrap();
            (accepted, answer[24..].to_vec())
        }

        fn nfs(&mut self, n: u32, args: &[Arg<'_>]) -> Vec<u8> {
            let (accepted, result) = self.call((PROGRAM, 3, n), &written(args));
            assert_eq!(accepted, 0, "procedure {n}");
            result
        }

        /// The result of @n, which succeeds, after its status.
        fn ok(&mut self, n: u32, args: &[Arg<'_>]) -> Vec<u8> {
            let result = self.nfs(n, args);
            assert_eq!(result[..4], [0; 4], "procedure {n}");
            result[4..].to_vec()
        }

        /// The status of @n, which fails.
        fn no(&mut self, n: u32, args: &[Arg<'_>]) -> u32 {
            let status = Reader::new(&self.nfs(n, args)).u32().unwrap();
            assert_ne!(status, 0, "procedure {n}");
            status
        }

        fn mounted(&mut self, path: &[u8]) -> Result<Vec<u8>, u32> {
            let (accepted, result) = self.call((MOUNT_PROGRAM, 3, 1), &written(&[Bytes(path)]));
            assert_eq!(accepted, 0);
            let mut r = Reader::new(&result);
            match r.u32().unwrap() {
                0 => Ok(r.opaque(MAX_HANDLE).unwrap().to_vec()),
                status => Err(status),
            }
        }

        fn root(&mut self) -> Vec<u8> {
            self.mounted(b"/").unwrap()
        }

        /// The handle of @path.
        fn at(&mut self, path: &str) -> Vec<u8> {
            let mut handle = self.root();
            for name in path.split('/') {
                let result = self.ok(3, &[Bytes(&handle), Bytes(name.as_bytes())]);
                handle = Reader::new(&result).opaque(MAX_HANDLE).unwrap().to_vec();
            }
            handle
        }

        /// What READ gives: the data, and whether that is the end.
        fn read(&mut self, file: &[u8], offset: u64, count: u32) -> (Vec<u8>, bool) {
            let result = self.ok(6, &[Bytes(file), Long(offset), N(count)]);
            let mut r = Reader::new(&result);
            given(&mut r);
            let (len, end) = (r.u32().unwrap(), r.u32().unwrap());
            let data = r.opaque(MAX_READ as usize).unwrap();
            assert_eq!((data.len(), r.u32()), (len as usize, None));
            (data.to_vec(), end == 1)
        }

        /// One answer of READDIR, or of READDIRPLUS, of at most @room bytes: the entries, and
        /// whether those are the last.
        fn page(&mut self, dir: &[u8], from: u64, plus: bool, room: u32) -> (Vec<Entry>, bool) {
            let args = [
                Bytes(dir),
                Long(from),
                Long(self.verifier),
                N(room),
                N(room),
            ];
            let result = match plus {
                true => self.ok(17, &args),
                false => self.ok(16, &args[..4]),
            };
            assert!(result.len() + 4 <= room as usize);
            let mut r = Reader::new(&result);
            given(&mut r);
            self.verifier = r.u64().unwrap();
            let mut entries = Vec::new();
            while r.u32() == Some(1) {
                let id = r.u64().unwrap();
                assert_ne!(id, 0);
                let name = r.opaque(MAX_PATH).unwrap().to_vec();
                let cookie = r.u64().unwrap();
                let mut handle = None;
                if plus && r.u32() == Some(1) {
                    assert_eq!(attributes(&mut r).id, id);
                }
                if plus && r.u32() == Some(1) {
                    handle = Some(r.opaque(MAX_HANDLE).unwrap().to_vec());
                }
                entries.push((name, cookie, handle));
            }
            let end = r.u32().unwrap() == 1;
            assert_eq!(r.u32(), None);
            (entries, end)
        }
    }

    fn tree() -> TestTree {
        TestTree::new()
            .dir("d")
            .file("d/f", b"hello")
            .perm("d/f", 0o4640)
            .file("d/run", b"#!")
            .perm("d/run", 0o755)
            .symlink("link", b"d/f")
            .pipe("pipe")
    }

    #[test]
    fn only_the_root_is_mounted_and_only_by_its_user() {
        let (code, said) = served(&tree(), |c| {
            let root = c.root();
            let result = c.ok(1, &[Bytes(&root)]);
            let a = attributes(&mut Reader::new(&result));
            assert_eq!((a.kind, a.mode, a.uid), (2, 0o755, UID));
            assert_eq!(c.mounted(b"/d"), Err(Status::NoEntry as u32));
            for uid in [Some(502), None] {
                c.uid = uid;
                assert_eq!(c.mounted(b"/"), Err(Status::Access as u32));
                assert!((1..=21).all(|n| c.no(n, &[Bytes(&root)]) == Status::Access as u32));
                // not its mount to end
                c.call((MOUNT_PROGRAM, 1, 3), &written(&[Bytes(b"/")]));
                assert!(!c.server.unmounted());
            }
            c.uid = Some(0);
            assert_eq!(c.root(), root);
            c.call((MOUNT_PROGRAM, 1, 3), &written(&[Bytes(b"/")]));
            assert!(c.server.unmounted());
        });
        assert_eq!((code, said.as_str()), (0, ""));
    }

    #[test]
    fn a_name_leads_to_a_file_and_its_attributes() {
        served(&tree(), |c| {
            let (root, d) = (c.root(), c.at("d"));
            let result = c.ok(3, &[Bytes(&d), Bytes(b"f")]);
            let mut r = Reader::new(&result);
            let file = r.opaque(MAX_HANDLE).unwrap().to_vec();
            let a = given(&mut r);
            // no setuid
            assert_eq!((a.kind, a.mode, a.uid, a.size), (1, 0o640, UID, 5));
            assert_eq!((given(&mut r).kind, r.u32()), (2, None));
            let result = c.ok(1, &[Bytes(&file)]);
            assert_eq!(attributes(&mut Reader::new(&result)), a);

            assert_eq!(c.at("d/."), d);
            for (dir, name, status) in [
                (&d, &b"F"[..], Status::NoEntry),
                (&d, &b""[..], Status::NoEntry),
                (&root, &b"d/f"[..], Status::NoEntry),
                (&d, &b".."[..], Status::Invalid),
                (&file, &b"f"[..], Status::NotDir),
            ] {
                assert_eq!(c.no(3, &[Bytes(dir), Bytes(name)]), status as u32);
            }
        });
    }

    #[test]
    fn only_the_servers_own_handles_lead_anywhere() {
        served(&tree(), |c| {
            let file = c.at("d/f");
            let mut other = file.clone();
            other[15] ^= 1;
            for wrong in [&other[..], &file[..27], &[&file[..], b"x"].concat(), b""] {
                let bad = Status::BadHandle as u32;
                assert_eq!(c.no(1, &[Bytes(wrong)]), bad);
                assert_eq!(c.no(6, &[Bytes(wrong), Long(0), N(5)]), bad);
            }
            // its own, of a file that is not there
            let mut gone = file;
            gone[27] = 99;
            assert_eq!(c.no(1, &[Bytes(&gone)]), Status::Io as u32);
        });
    }

    #[test]
    fn what_may_be_done_is_only_to_read() {
        served(&tree(), |c| {
            for (path, may) in [
                ("d", READ | LOOKUP),
                ("d/f", READ),
                ("d/run", READ | EXECUTE),
                ("link", READ),
            ] {
                let file = c.at(path);
                let result = c.ok(4, &[Bytes(&file), N(0x3f)]);
                let mut r = Reader::new(&result);
                given(&mut r);
                assert_eq!(r.u32(), Some(may), "{path}");
            }
        });
    }

    #[test]
    fn every_write_is_refused() {
        // RFC 1813: SETATTR, WRITE to RENAME, LINK, COMMIT, each with a pre_op_attr and a
        // post_op_attr for what it changes; LINK has one more, RENAME a second pair
        let writes = [2, 7, 8, 9, 10, 11, 12, 13, 14, 15, 21].map(|n| {
            let absent = match n {
                14 => 4,
                15 => 3,
                _ => 2,
            };
            (n, absent)
        });
        served(&tree(), |c| {
            let root = c.root();
            for (n, absent) in writes {
                for args in [&[][..], &[Bytes(&root), Bytes(b"new"), N(0)]] {
                    let result = c.nfs(n, args);
                    let mut want = vec![N(Status::ReadOnly as u32)];
                    want.extend(std::iter::repeat_n(N(0), absent));
                    assert_eq!(result, written(&want), "procedure {n}");
                }
            }
        });
    }

    #[test]
    fn a_folder_comes_whole_in_answers_of_any_size() {
        let mut img = TestTree::new();
        let names: Vec<_> = (0..60).map(|i| format!("{i:0w$}", w = i % 7 + 2)).collect();
        for name in &names {
            img = img.file(name, b"");
        }
        let mut want: Vec<_> = [".", ".."]
            .into_iter()
            .chain(names.iter().map(String::as_str))
            .collect();
        want[2..].sort_unstable();
        served(&img, |c| {
            let root = c.root();
            for plus in [false, true] {
                for room in [264, 300, 511, 4096, 1 << 20] {
                    let (mut found, mut from) = (Vec::new(), 0);
                    loop {
                        let (entries, end) = c.page(&root, from, plus, room);
                        for (name, cookie, handle) in entries {
                            let name = String::from_utf8(name).unwrap();
                            let own = name.starts_with('.');
                            assert_eq!(handle.is_some(), plus && !own, "{name}");
                            if let Some(handle) = handle {
                                assert_eq!(handle, c.at(&name));
                            }
                            found.push(name);
                            from = cookie;
                        }
                        if end {
                            break;
                        }
                    }
                    assert_eq!(found, want, "{room} bytes");
                }
            }
            let mut no = |cookie, room| {
                let args = [Bytes(&root), Long(cookie), Long(c.verifier), N(room)];
                c.no(16, &args)
            };
            assert_eq!(no(0, 120), Status::TooSmall as u32);
            assert_eq!(no(0, 0), Status::TooSmall as u32);
            assert_eq!(no(63, 4096), Status::BadCookie as u32);
            assert_eq!(no(u64::MAX, 4096), Status::BadCookie as u32);
            // after the last there is nothing, and that is the end
            assert_eq!(c.page(&root, 62, false, 4096), (vec![], true));
            let file = c.at("00");
            let args = [Bytes(&file), Long(0), Long(0), N(4096)];
            assert_eq!(c.no(16, &args), Status::NotDir as u32);
        });
    }

    #[test]
    fn a_file_is_read_from_any_place() {
        let data: Vec<u8> = (0..PIECE * 2 + 100).map(|i| (i % 251) as u8).collect();
        let img = TestTree::new().file("f", &data).file("empty", b"").dir("d");
        served(&img, |c| {
            let f = c.at("f");
            for offset in [
                0,
                1,
                PIECE - 1,
                PIECE,
                PIECE * 2 + 99,
                data.len(),
                data.len() + 9,
            ] {
                for count in [0, 1, 100, PIECE + 1, PIECE * 9, u32::MAX as usize] {
                    let start = offset.min(data.len());
                    let end = (offset + count).min(data.len()).max(start);
                    let got = c.read(&f, offset as u64, count as u32);
                    let last = offset + count >= data.len();
                    assert_eq!(got, (data[start..end].to_vec(), last), "{offset}, {count}");
                }
            }
            assert_eq!(c.read(&f, u64::MAX, 5), (vec![], true));
            let empty = c.at("empty");
            assert_eq!(c.read(&empty, 0, 5), (vec![], true));
            let d = c.at("d");
            let args = [Bytes(&d), Long(0), N(5)];
            assert_eq!(c.no(6, &args), Status::IsDir as u32);
        });
        // each piece once, though asked for in bits
        let img = TestTree::new().file("f", &data);
        served(&img, |c| {
            let f = c.at("f");
            (0..data.len()).step_by(512).for_each(|at| {
                c.read(&f, at as u64, 512);
            });
        });
        assert_eq!(img.reads(), 3);
    }

    #[test]
    fn a_link_says_where_it_leads() {
        let img = tree().bad_symlink("bad");
        let (code, said) = served(&img, |c| {
            let link = c.at("link");
            let result = c.ok(5, &[Bytes(&link)]);
            let mut r = Reader::new(&result);
            assert_eq!(given(&mut r).kind, 5);
            assert_eq!((r.opaque(99), r.u32()), (Some(&b"d/f"[..]), None));
            let (file, bad) = (c.at("d/f"), c.at("bad"));
            assert_eq!(c.no(5, &[Bytes(&file)]), Status::Invalid as u32);
            assert_eq!(c.no(5, &[Bytes(&bad)]), Status::Io as u32);
        });
        assert_eq!(code, 6, "{said}");
    }

    #[test]
    fn a_target_that_macos_would_cut_is_refused_and_named_once() {
        let img = TestTree::new()
            .symlink("fits", &[b't'; 1023])
            .symlink("long", &[b't'; 1024]);
        let (code, said) = served(&img, |c| {
            let (fits, long) = (c.at("fits"), c.at("long"));
            let result = c.ok(5, &[Bytes(&fits)]);
            let mut r = Reader::new(&result);
            given(&mut r);
            assert_eq!(r.opaque(9999), Some(&[b't'; 1023][..]));
            for _ in 0..2 {
                // the number of macOS's ENAMETOOLONG
                assert_eq!(c.no(5, &[Bytes(&long)]), 63);
            }
            let result = c.ok(1, &[Bytes(&long)]);
            assert_eq!(attributes(&mut Reader::new(&result)).size, 1024);
        });
        assert_eq!(code, 7, "{said}");
        assert_eq!(said.matches("bcm: left out: inode 1:").count(), 1, "{said}");
        assert!(said.ends_with("bcm: left out, in all: 1\n"), "{said}");
    }

    #[test]
    fn the_inode_of_a_file_is_read_once() {
        let img = tree();
        served(&img, |c| {
            let f = c.at("d/f");
            let before = img.inodes_read();
            for _ in 0..3 {
                c.ok(1, &[Bytes(&f)]);
                c.ok(4, &[Bytes(&f), N(READ)]);
                c.read(&f, 0, 5);
            }
            assert_eq!(img.inodes_read(), before);
        });
    }

    #[test]
    fn a_damaged_file_is_an_error_from_then_on() {
        let img = TestTree::new().file_cut("f", &[1; PIECE * 2], PIECE);
        let (code, said) = served(&img, |c| {
            let f = c.at("f");
            assert_eq!(c.read(&f, 0, 9), (vec![1; 9], false));
            let io = Status::Io as u32;
            assert_eq!(c.no(6, &[Bytes(&f), Long(PIECE as u64 - 1), N(2)]), io);
            // what came before may be as wrong
            assert_eq!(c.no(6, &[Bytes(&f), Long(0), N(9)]), io);
            assert_eq!(c.no(4, &[Bytes(&f), N(READ)]), io);
        });
        assert_eq!(code, 6);
        assert_eq!(said.matches("bcm: not read: inode ").count(), 1, "{said}");
    }

    #[test]
    fn what_cannot_be_trusted_is_not_opened() {
        for img in [
            TestTree::new().file("f", b"1").doubtful("f", 1).damaged(),
            TestTree::new().file("f", b"1").unverified("f"),
            TestTree::new().file("f", b"").cut_offs_unread(),
        ] {
            let (code, _) = served(&img, |c| {
                let f = c.at("f");
                let io = Status::Io as u32;
                assert_eq!(c.no(4, &[Bytes(&f), N(READ)]), io);
                assert_eq!(c.no(6, &[Bytes(&f), Long(0), N(1)]), io);
            });
            assert_eq!((code, img.reads()), (6, 0));
        }
    }

    #[test]
    fn once_too_many_were_refused_only_what_is_known_to_be_good_is_opened() {
        let mut img = TestTree::new().file("good", b"1").file("new", b"1");
        let bad = ["a", "b", "c", "d", "e"];
        for name in bad {
            img = img.file_cut(name, &[1; PIECE * 2], PIECE);
        }
        let (code, said) = served(&img, |c| {
            c.server.max_known = bad.len() - 1;
            let (good, new, bad) = (c.at("good"), c.at("new"), bad.map(|n| c.at(n)));
            let io = Status::Io as u32;
            assert_eq!(c.read(&good, 0, 9).0, b"1");
            assert_eq!(c.read(&bad[4], 0, 1).0, [1]);
            for file in &bad {
                let cut = Long(PIECE as u64);
                assert_eq!(c.no(6, &[Bytes(file), cut, N(1)]), io);
            }
            // also the last, which there was no room for: its start could be read before
            for file in bad.iter().chain([&new]) {
                assert_eq!(c.no(6, &[Bytes(file), Long(0), N(1)]), io);
                assert_eq!(c.no(4, &[Bytes(file), N(READ)]), io);
            }
            assert_eq!(c.read(&good, 0, 9).0, b"1");
        });
        assert_eq!(code, 6);
        let line = "bcm: 4 files and folders were refused: ";
        assert_eq!(said.matches(line).count(), 1, "{said}");
    }

    #[test]
    fn what_does_not_fit_together_is_noted_once_and_read() {
        let img = TestTree::new().file("f", b"1").doubtful("f", 1);
        let (code, said) = served(&img, |c| {
            let f = c.at("f");
            c.ok(4, &[Bytes(&f), N(READ)]);
            for _ in 0..2 {
                assert_eq!(c.read(&f, 0, 9), (b"1".to_vec(), true));
                c.server.good.clear();
            }
        });
        assert_eq!(code, 0, "{said}");
        let note = "its extents are wrong; nothing else is known to be wrong with it so far";
        assert_eq!(said.matches("bcm: note: inode 1:").count(), 1, "{said}");
        assert_eq!(said.matches(note).count(), 1, "{said}");
    }

    /// That @name of the root is a stand-in for every call, and what its handle is.
    fn stands_in(c: &mut Client<'_, '_>, name: &[u8]) -> Vec<u8> {
        let root = c.root();
        let result = c.ok(3, &[Bytes(&root), Bytes(name)]);
        let mut r = Reader::new(&result);
        let handle = r.opaque(MAX_HANDLE).unwrap().to_vec();
        let a = given(&mut r);
        assert_eq!((a.kind, a.mode, a.uid, a.size), (1, 0, UID, 1));
        assert_eq!(a.times, [0; 3]);
        assert_eq!((given(&mut r).kind, r.u32()), (2, None));
        // the same attributes, and again the same handle
        let result = c.ok(1, &[Bytes(&handle)]);
        assert_eq!(attributes(&mut Reader::new(&result)), a);
        assert_eq!(c.at(std::str::from_utf8(name).unwrap()), handle);
        // page() compares the numbers of the file with and without attributes
        for plus in [true, false] {
            let args = [Bytes(&root), Long(0), Long(0), N(4096), N(4096)];
            let result = match plus {
                true => c.ok(17, &args),
                false => c.ok(16, &args[..4]),
            };
            let id = a.id.to_be_bytes();
            assert!(result.windows(8).any(|w| w == id), "{plus}");
        }
        let (entries, _) = c.page(&root, 0, true, 4096);
        let entry = entries.iter().find(|e| e.0 == name).unwrap();
        assert_eq!(entry.2.as_ref(), Some(&handle));

        // whatever is done with it but to look at it
        let io = Status::Io as u32;
        for (n, args) in [
            (3, vec![Bytes(b"x")]),
            (4, vec![N(READ)]),
            (5, vec![]),
            (6, vec![Long(0), N(1)]),
            (16, vec![Long(0), Long(0), N(4096)]),
            (17, vec![Long(0), Long(0), N(4096), N(4096)]),
            (18, vec![]),
            (19, vec![]),
            (20, vec![]),
        ] {
            let args = [vec![Bytes(&handle)], args].concat();
            assert_eq!(c.no(n, &args), io, "procedure {n}");
        }
        handle
    }

    #[test]
    fn an_entry_that_may_lead_to_the_wrong_file_is_a_stand_in() {
        let img = TestTree::new()
            .no_inode("gone")
            .file("other", b"1")
            .wrong_entry("other")
            .file("kind", b"1")
            .listed_as("kind", Kind::Dir)
            .file("cut", b"1")
            .cut_off_file("cut")
            .file_of("huge", u64::MAX)
            .dir("dir")
            .wrong_entry("dir")
            .file("lost", b"1")
            .misplaced("lost")
            .file("good", b"1");
        let bad = ["cut", "dir", "gone", "huge", "kind", "lost", "other"];
        let (code, said) = served(&img, |c| {
            let root = c.root();
            let (entries, end) = c.page(&root, 0, true, 4096);
            assert_eq!((entries.len(), end), (2 + bad.len() + 1, true));
            let handles: Vec<_> = bad.iter().map(|n| stands_in(c, n.as_bytes())).collect();
            let all: HashSet<_> = handles.iter().collect();
            assert_eq!(all.len(), bad.len());
            let good = c.at("good");
            assert!(!handles.contains(&good));
            assert_eq!(c.read(&good, 0, 9), (b"1".to_vec(), true));
            // what is not in the image is not there
            let args = [Bytes(&root), Bytes(b"none")];
            assert_eq!(c.no(3, &args), Status::NoEntry as u32);
        });
        assert_eq!(code, 6);
        for name in bad {
            let line = format!("bcm: not read: {name} in the folder 1:");
            assert_eq!(said.matches(&line).count(), 1, "{name}: {said}");
        }
        assert_eq!(said.matches("bcm: not read: ").count(), bad.len(), "{said}");
    }

    #[test]
    fn an_entry_in_the_wrong_place_is_there_before_its_folder_was_listed() {
        let img = TestTree::new().file("lost", b"1").misplaced("lost");
        let (code, said) = served(&img, |c| {
            // a look-up is the first that is asked of the folder
            stands_in(c, b"lost");
        });
        assert_eq!(code, 6);
        assert_eq!(said.matches("bcm: not read: lost in ").count(), 1, "{said}");
    }

    #[test]
    fn where_nothing_can_be_looked_up_only_what_is_listed_has_a_stand_in() {
        let img = TestTree::new().file("f", b"1").no_lookups("/");
        let (code, _) = served(&img, |c| {
            // first a name that may be in the image, or not
            let root = c.root();
            let args = [Bytes(&root), Bytes(b"none")];
            assert_eq!(c.no(3, &args), Status::Io as u32);
            stands_in(c, b"f");
        });
        assert_eq!(code, 6);
    }

    #[test]
    fn a_handle_is_of_a_file_or_of_a_stand_in() {
        let img = tree();
        served(&img, |c| {
            let number = |id: u64| [&SECRET[..], &id.to_be_bytes()].concat();
            assert_eq!(c.no(1, &[Bytes(&number(5))]), Status::BadHandle as u32);
            let it = StandIn { id: STAND_IN | 5 };
            let handle = c.server.handle(Handle::StandIn(it));
            assert_eq!(handle, number(STAND_IN | 5));
            assert_eq!(c.server.of_handle(&handle), Ok(Handle::StandIn(it)));
            // the largest number that a file could have
            let file = Handle::File(SubvolInum {
                subvol: u32::MAX,
                inum: u64::MAX,
            });
            assert_eq!(c.server.of_handle(&c.server.handle(file)), Ok(file));
        });
    }

    #[test]
    fn a_folder_that_may_have_more_does_not_end() {
        for img in [
            TestTree::new().file("a", b"").cut_dir("/"),
            TestTree::new().file("a", b"").doubtful_dir("/"),
            TestTree::new().file("a", b"").file_named(b"b/c", b""),
        ] {
            let (code, _) = served(&img, |c| {
                let root = c.root();
                let (entries, end) = c.page(&root, 0, false, 4096);
                assert_eq!((entries.len(), end), (3, false));
                let args = [Bytes(&root), Long(3), Long(c.verifier), N(4096)];
                assert_eq!(c.no(16, &args), Status::Io as u32);
            });
            assert_eq!(code, 6);
        }
    }

    #[test]
    fn a_folder_with_other_names_when_it_is_read_again_does_not_go_on() {
        let img = TestTree::new().file("a", b"").file("b", b"").file("c", b"");
        let (code, said) = served(&img.vanishing("a"), |c| {
            let root = c.root();
            // two entries, and `.` and `..`
            let (entries, end) = c.page(&root, 0, false, 4 + 88 + 8 + 4 * 28 + 8);
            assert_eq!((entries.len(), end), (4, false));
            // the same names: it goes on
            assert_eq!(c.page(&root, 4, false, 4096).0.len(), 1);
            c.server.listings.clear();
            for _ in 0..2 {
                let args = [Bytes(&root), Long(4), Long(c.verifier), N(4096)];
                assert_eq!(c.no(16, &args), Status::Io as u32);
            }
            // from the start it can be read
            let (entries, end) = c.page(&root, 0, false, 4096);
            assert_eq!((entries.len(), end), (4, true));
        });
        assert_eq!(code, 6);
        let why = "its names are not the same when they are read again";
        assert_eq!(said.matches(why).count(), 1, "{said}");
    }

    #[test]
    fn a_folder_with_more_names_than_there_is_room_for_does_not_end() {
        let img = TestTree::new().file("a", b"").file("b", b"");
        let (code, said) = served(&img, |c| {
            c.server.max_listing = size_of::<crate::walk::Listed>() as u64 + 1;
            let root = c.root();
            let (entries, end) = c.page(&root, 0, false, 4096);
            assert_eq!((entries.len(), end), (3, false));
            let args = [Bytes(&root), Long(3), Long(c.verifier), N(4096)];
            assert_eq!(c.no(16, &args), Status::Io as u32);
            // what is past it can be looked up
            c.at("b");
        });
        assert_eq!(code, 6);
        assert!(
            said.contains("more names than are held in memory"),
            "{said}"
        );
    }

    #[test]
    fn what_there_is_to_say_of_the_filesystem() {
        served(&tree(), |c| {
            let root = c.root();
            for (n, len) in [(18, 6 * 8 + 4), (19, 7 * 4 + 8 + 8 + 4), (20, 6 * 4)] {
                let result = c.ok(n, &[Bytes(&root)]);
                let mut r = Reader::new(&result);
                given(&mut r);
                assert_eq!(result.len(), 4 + 84 + len, "procedure {n}");
            }
        });
    }

    #[test]
    fn a_malformed_call_is_garbage_and_no_crash() {
        const GARBAGE: u32 = 4;
        served(&tree(), |c| {
            let (root, long) = (c.root(), vec![0; 5000]);
            for (n, args) in [
                (1, vec![Bytes(&root)]),
                (3, vec![Bytes(&root), Bytes(b"d")]),
                (4, vec![Bytes(&root), N(1)]),
                (5, vec![Bytes(&root)]),
                (16, vec![Bytes(&root), Long(0), Long(0), N(999)]),
                (17, vec![Bytes(&root), Long(0), Long(0), N(999), N(999)]),
                (20, vec![Bytes(&root)]),
            ] {
                let args = written(&args);
                for len in 0..args.len() {
                    let (accepted, _) = c.call((PROGRAM, 3, n), &args[..len]);
                    assert_eq!(accepted, GARBAGE, "procedure {n}, {len} bytes");
                }
            }
            let (accepted, _) = c.call((PROGRAM, 3, 1), &written(&[Bytes(&long)]));
            assert_eq!(accepted, GARBAGE);
            let args = written(&[Bytes(&root), Bytes(&long)]);
            assert_eq!(c.call((PROGRAM, 3, 3), &args).0, GARBAGE);
            assert_eq!(c.call((PROGRAM, 3, 1), &[0xff; 64]).0, GARBAGE);
            assert_eq!(c.call((MOUNT_PROGRAM, 3, 1), b"").0, GARBAGE);

            // no such program, version, procedure
            assert_eq!(c.call((100_000, 2, 3), b"").0, 1);
            assert_eq!(c.call((PROGRAM, 4, 1), b""), (2, written(&[N(3), N(3)])));
            assert_eq!(c.call((PROGRAM, 3, 22), b"").0, 3);
            assert_eq!(c.call((MOUNT_PROGRAM, 3, 6), b"").0, 3);
            assert_eq!(c.call((PROGRAM, 3, 0), b""), (0, vec![]));
            assert_eq!(c.server.answer(b"no call"), None);
        });
    }

    #[test]
    fn a_file_and_its_snapshot_are_two() {
        let id = |subvol, inum| file_id(SubvolInum { subvol, inum });
        assert_eq!(id(1, 4096), 4096);
        let mut all: Vec<_> = (1..50)
            .flat_map(|s| (4096..4200).map(move |i| id(s, i)))
            .collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 49 * 104);
        // none is 0, whatever number an image invents
        let mixed = id(2, 0);
        assert_ne!(mixed, STAND_IN);
        for zero in [id(1, 0), id(2, mixed)] {
            assert_eq!(zero, STAND_IN);
        }
    }
}
