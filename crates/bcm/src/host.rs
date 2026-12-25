// SPDX-License-Identifier: GPL-2.0
//! Every change an export makes on the host. All is done by a single name in an
//! open directory: so no path is too long, and no link is followed, whatever the
//! image holds. Nothing here is only a Mac's.

use crate::out::Out;
use bcm_core::sparse::SparseFile;
use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, Stat, Timespec, Timestamps, UTIME_OMIT, fchmod, fstat,
    fsync, futimens, linkat, mkdirat, openat, renameat, renameat_with, statat, symlinkat, unlinkat,
    utimensat,
};
use rustix::io::Errno;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// What a file or a directory is told by, whatever name leads to it: its device
/// and its inode.
pub type Id = (u64, u64);

#[allow(
    clippy::unnecessary_cast,
    reason = "the types differ from system to system"
)]
fn id(stat: &Stat) -> Id {
    (stat.st_dev as u64, stat.st_ino as u64)
}

pub fn id_of(file: impl AsFd) -> io::Result<Id> {
    Ok(id(&fstat(file)?))
}

/// @name, if it is one: what leads out of its directory is none.
fn single(name: &[u8]) -> io::Result<&[u8]> {
    match name {
        b"" | b"." | b".." => Err(Errno::INVAL.into()),
        n if n.contains(&b'/') || n.contains(&0) => Err(Errno::INVAL.into()),
        n => Ok(n),
    }
}

/// What a file system answers to a call that it does not have.
const CANNOT: [Errno; 4] = [Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS];

/// The calls that make something in the open directory @at: the system's, or a
/// test's. None goes past a name that is there, or follows a link.
pub trait Host {
    fn open_dir(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<OwnedFd> {
        let how = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(openat(at, single(name)?, how, Mode::empty())?)
    }

    /// Until its mode is set at the end it is the user's alone.
    fn make_dir(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
        Ok(mkdirat(at, single(name)?, Mode::RWXU)?)
    }

    /// A new file, until its mode is set the user's alone.
    fn create(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Box<dyn Out>> {
        let new = OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
        let how = OFlags::WRONLY | OFlags::CLOEXEC | new;
        let file = openat(at, single(name)?, how, Mode::RUSR | Mode::WUSR)?;
        Ok(Box::new(SparseFile::new(File::from(file))))
    }

    /// A symlink to @target, which is not looked at.
    fn link(&self, target: &[u8], at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
        Ok(symlinkat(target, at, single(name)?)?)
    }

    /// @from gets the name @to, if nothing has that.
    fn rename(&self, at: BorrowedFd<'_>, from: &[u8], to: &[u8]) -> io::Result<()> {
        let (from, to) = (single(from)?, single(to)?);
        match renameat_with(at, from, at, to, RenameFlags::NOREPLACE) {
            // not every file system can do both in one step
            Err(e) if CANNOT.contains(&e) => Ok(rename_in_steps(at, from, to)?),
            done => Ok(done?),
        }
    }

    /// @file, all of it written, closed. An error is one of an earlier write: some
    /// file systems, above all those of a network, tell it only now. With @wait it
    /// comes also from a disk that takes the data later, for which this then waits.
    fn close(&self, file: File, wait: bool) -> io::Result<()> {
        if wait {
            match fsync(&file) {
                Err(e) if CANNOT.contains(&e) => {}
                done => done?,
            }
        }
        Ok(nix::unistd::close(file)?)
    }

    fn remove(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
        Ok(unlinkat(at, single(name)?, AtFlags::empty())?)
    }

    /// What has the name @name: a link itself, not where it leads.
    fn id(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Id> {
        Ok(id(&statat(at, single(name)?, AtFlags::SYMLINK_NOFOLLOW)?))
    }
}

/// Host::rename() where the file system does not have it. A second name for the file
/// is given only if nothing has that yet. Where there are no second names either, as
/// on exFAT, a file that comes just between the look and the rename is replaced.
fn rename_in_steps(at: BorrowedFd<'_>, from: &[u8], to: &[u8]) -> Result<(), Errno> {
    let look = |name: &[u8]| statat(at, name, AtFlags::SYMLINK_NOFOLLOW);
    match linkat(at, from, at, to, AtFlags::empty()) {
        // the old name goes only if it is still that of the same file
        Ok(()) if id(&look(from)?) == id(&look(to)?) => unlinkat(at, from, AtFlags::empty()),
        Ok(()) => Ok(()),
        Err(e) if e == Errno::PERM || CANNOT.contains(&e) => match look(to) {
            Ok(_) => Err(Errno::EXIST),
            Err(Errno::NOENT) => renameat(at, from, at, to),
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

pub struct System;

impl Host for System {}

/// Whether @e, from a call that makes something new, is about its name: nothing
/// else in those calls differs from one entry to the next.
pub fn refuses_name(e: &io::Error) -> bool {
    let name = [Errno::ILSEQ, Errno::INVAL, Errno::NAMETOOLONG];
    Errno::from_io_error(e).is_some_and(|e| name.contains(&e))
}

/// The bits of @mode for reading, writing and running. Never those that give a
/// program its owner's rights.
pub fn set_mode(file: impl AsFd, mode: u32) -> io::Result<()> {
    Ok(fchmod(file, Mode::from_raw_mode((mode & 0o777) as _))?)
}

/// The time of the last change; that of the last use is left as it is.
fn changed_at((sec, nsec): (i64, u32)) -> Timestamps {
    Timestamps {
        last_access: Timespec {
            tv_sec: 0,
            tv_nsec: UTIME_OMIT,
        },
        last_modification: Timespec {
            tv_sec: sec,
            tv_nsec: nsec.into(),
        },
    }
}

pub fn set_time(file: impl AsFd, time: (i64, u32)) -> io::Result<()> {
    Ok(futimens(file, &changed_at(time))?)
}

/// The time of the link @name itself.
pub fn set_link_time(at: BorrowedFd<'_>, name: &[u8], time: (i64, u32)) -> io::Result<()> {
    let flags = AtFlags::SYMLINK_NOFOLLOW;
    Ok(utimensat(at, single(name)?, &changed_at(time), flags)?)
}

/// A name in an open directory of the target.
pub struct Spot {
    pub dir: Rc<OwnedFd>,
    pub name: Vec<u8>,
    /// Its path, only to be shown.
    pub path: PathBuf,
}

/// The most directories open at a time, besides the target itself: macOS lets a
/// program have 256 files open.
const MAX_OPEN: usize = 32;

/// The directories below the target, opened one from the other. The last ones on
/// the way to the one last asked for stay open.
pub struct Dirs {
    top: Rc<OwnedFd>,
    way: Vec<(Vec<u8>, Option<Rc<OwnedFd>>)>,
}

impl Dirs {
    /// Those below @dir, which is made if it is not there. It is the user's own
    /// path, so links in it are followed.
    pub fn below(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let how = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Ok(Dirs {
            top: Rc::new(rustix::fs::open(dir, how, Mode::empty())?),
            way: Vec::new(),
        })
    }

    /// The directory at @path below the target; the target itself if that is empty.
    pub fn open(&mut self, host: &dyn Host, path: &[u8]) -> io::Result<Rc<OwnedFd>> {
        let names: Vec<_> = match path {
            b"" => Vec::new(),
            path => path.split(|&b| b == b'/').collect(),
        };
        let on_the_way = self.way.iter().zip(&names);
        let shared = on_the_way.take_while(|(w, n)| w.0 == **n).count();
        self.way.truncate(shared);
        let open = self.way.iter().rposition(|w| w.1.is_some());
        self.way.truncate(open.map_or(0, |at| at + 1));
        let nearest = self.way.last().and_then(|w| w.1.clone());
        let mut dir = nearest.unwrap_or_else(|| self.top.clone());
        for name in names.iter().skip(self.way.len()) {
            dir = Rc::new(host.open_dir(dir.as_fd(), name)?);
            self.way.push((name.to_vec(), Some(dir.clone())));
            if let Some((_, old)) = self.way.iter_mut().rev().nth(MAX_OPEN) {
                *old = None;
            }
        }
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tree::Scratch;
    use std::cell::Cell;
    use std::os::unix::fs::{MetadataExt, symlink};

    /// @to made, and open.
    fn top(to: &Scratch) -> Rc<OwnedFd> {
        Dirs::below(&to.0).unwrap().top
    }

    #[test]
    fn a_name_that_leads_elsewhere_is_none() {
        let to = Scratch::new("host-single");
        let dir = top(&to);
        let dir = dir.as_fd();
        for name in [&b""[..], b".", b"..", b"../x", b"a/b", b"/x", b"x\0y"] {
            for r in [
                System.make_dir(dir, name),
                System.create(dir, name).map(drop),
                System.link(b"x", dir, name),
                System.rename(dir, b"x", name),
                System.remove(dir, name),
                System.open_dir(dir, name).map(drop),
                System.id(dir, name).map(drop),
            ] {
                assert!(refuses_name(&r.unwrap_err()), "{name:?}");
            }
        }
        assert_eq!(to.holds(), [""; 0]);
    }

    #[test]
    fn nothing_that_is_there_is_replaced_and_no_link_followed() {
        let (to, outside) = (Scratch::new("host-there"), Scratch::new("host-outside"));
        let dir = top(&to);
        let dir = dir.as_fd();
        std::fs::create_dir(&outside.0).unwrap();
        std::fs::write(outside.0.join("f"), b"mine").unwrap();
        symlink(&outside.0, to.0.join("dir")).unwrap();
        symlink(outside.0.join("f"), to.0.join("file")).unwrap();
        symlink(outside.0.join("new"), to.0.join("broken")).unwrap();
        System.create(dir, b"part").unwrap();
        for name in [&b"dir"[..], b"file", b"broken"] {
            for r in [
                System.make_dir(dir, name),
                System.create(dir, name).map(drop),
                System.link(b"x", dir, name),
                System.rename(dir, b"part", name),
            ] {
                assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            }
            assert!(System.open_dir(dir, name).is_err());
        }
        System.rename(dir, b"part", b"whole").unwrap();
        System.remove(dir, b"file").unwrap();
        assert_eq!(outside.holds(), ["f"]);
        assert_eq!(outside.read("f"), b"mine");
    }

    #[test]
    fn a_rename_in_steps_replaces_nothing_and_leaves_one_name() {
        let to = Scratch::new("host-steps");
        let dir = top(&to);
        std::fs::write(to.0.join("part"), b"new").unwrap();
        std::fs::write(to.0.join("there"), b"mine").unwrap();
        let rename = |name: &[u8]| rename_in_steps(dir.as_fd(), b"part", name);
        assert_eq!(rename(b"there"), Err(Errno::EXIST));
        assert_eq!(to.holds(), ["part", "there"]);
        assert_eq!(rename(b"whole"), Ok(()));
        assert_eq!(to.holds(), ["there", "whole"]);
        assert_eq!(
            (to.read("there"), to.read("whole")),
            (b"mine".into(), b"new".into())
        );
        assert_eq!(rename(b"again"), Err(Errno::NOENT));
    }

    #[test]
    fn a_mode_never_gives_somebody_else_s_rights() {
        let to = Scratch::new("host-mode");
        let dir = top(&to);
        let file = System.create(dir.as_fd(), b"f").unwrap().finish().unwrap();
        for (mode, want) in [(0o107_755, 0o755), (0o101_000, 0), (0o100_640, 0o640)] {
            set_mode(&file, mode).unwrap();
            assert_eq!(file.metadata().unwrap().mode() & 0o7777, want);
        }
    }

    /// The system, but that it counts how many directories it opens.
    struct Counting(Cell<usize>);

    impl Host for Counting {
        fn open_dir(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<OwnedFd> {
            self.0.set(self.0.get() + 1);
            System.open_dir(at, name)
        }
    }

    #[test]
    fn only_some_of_the_directories_on_a_long_way_stay_open() {
        const DEPTH: usize = 3 * MAX_OPEN;
        let to = Scratch::new("host-deep");
        let mut dirs = Dirs::below(&to.0).unwrap();
        let host = Counting(Cell::new(0));
        let way = |n: usize| vec!["d"; n].join("/").into_bytes();
        let mut ids = Vec::new();
        for n in 0..DEPTH {
            let dir = dirs.open(&host, &way(n)).unwrap();
            ids.push(id_of(&dir).unwrap());
            host.make_dir(dir.as_fd(), b"d").unwrap();
            let open = dirs.way.iter().filter(|w| w.1.is_some()).count();
            assert!(open <= MAX_OPEN, "{open}");
        }
        assert_eq!(host.0.get(), DEPTH - 1);
        // and back: from the top again only once for as many as stay open
        for n in (0..DEPTH).rev() {
            let dir = dirs.open(&host, &way(n)).unwrap();
            assert_eq!(id_of(&dir).unwrap(), ids[n]);
            let open = dirs.way.iter().filter(|w| w.1.is_some()).count();
            assert!(open <= MAX_OPEN, "{open}");
        }
        assert!(host.0.get() < 5 * DEPTH, "{}", host.0.get());
    }
}
