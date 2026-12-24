// SPDX-License-Identifier: GPL-2.0
//! The files an export makes on the host.

use crate::walk::host_shown;
use bcm_core::sparse::SparseFile;
use std::fs::File;
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A file being exported.
pub trait Out {
    /// @data at the end of what was written so far.
    fn write(&mut self, data: &[u8]) -> io::Result<()>;

    /// The file, all of it written.
    fn finish(self: Box<Self>) -> io::Result<File>;
}

impl Out for SparseFile {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        SparseFile::write(self, data)
    }

    fn finish(self: Box<Self>) -> io::Result<File> {
        SparseFile::finish(*self)
    }
}

/// What makes the files of an export: create(), or a test's.
pub type Create<'a> = dyn Fn(&Path) -> io::Result<Box<dyn Out>> + 'a;

/// A new file at @path; one that is there is left alone, an error.
pub fn create(path: &Path) -> io::Result<Box<dyn Out>> {
    let f = File::options().write(true).create_new(true).open(path)?;
    Ok(Box::new(SparseFile::new(f)))
}

pub fn is_full(e: &io::Error) -> bool {
    use io::ErrorKind::{QuotaExceeded, StorageFull};
    matches!(e.kind(), QuotaExceeded | StorageFull)
}

/// Where a file goes that is only looked at.
pub struct Nowhere;

impl Out for Nowhere {
    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }

    fn finish(self: Box<Self>) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// @out, all of it written by @write; closed if that fails, so that it can be
/// removed.
pub fn written(
    mut out: Box<dyn Out>,
    write: impl FnOnce(&mut dyn Out) -> io::Result<()>,
) -> io::Result<File> {
    write(&mut *out)?;
    out.finish()
}

/// @why, the file at @at removed, of which not enough could be read.
pub fn gone(at: &Path, why: String) -> String {
    match std::fs::remove_file(at) {
        Ok(()) => why,
        Err(e) => format!(
            "{why}; {} is INCOMPLETE and could not be removed ({e}): delete it",
            host_shown(at)
        ),
    }
}

/// An error if there is something at @to.
pub fn free(to: &Path) -> io::Result<()> {
    match to.symlink_metadata() {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        // what is wrong with the name, its use says
        Err(_) => Ok(()),
    }
}

/// The whole file at @part given its name @to, if nothing has that by now: a
/// rename overwrites.
pub fn named(part: &Path, to: &Path) -> io::Result<()> {
    patiently(|| free(to).and_then(|()| std::fs::rename(part, to)))
}

/// @step, tried again for about a second: a virus scanner on Windows holds a
/// new file for a moment. A name that is taken or too long stays so.
fn patiently(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    use io::ErrorKind::{AlreadyExists, InvalidFilename};
    for wait in [10, 40, 150, 300, 500] {
        match step() {
            Err(e) if !matches!(e.kind(), AlreadyExists | InvalidFilename) => {
                std::thread::sleep(Duration::from_millis(wait));
            }
            r => return r,
        }
    }
    step()
}

/// @e, the file at @to removed, which it left incomplete.
pub fn removed(to: &Path, e: io::Error) -> io::Error {
    match std::fs::remove_file(to) {
        Ok(()) => e,
        Err(why) => io::Error::new(
            e.kind(),
            format!("{e}; the file is INCOMPLETE and could not be removed ({why}): delete it"),
        ),
    }
}

/// None when the host's clock cannot hold it: Windows' ends in 30828.
pub fn host_time(sec: i64, nsec: u32) -> Option<SystemTime> {
    let whole = Duration::from_secs(sec.unsigned_abs());
    let t = match sec < 0 {
        true => UNIX_EPOCH.checked_sub(whole),
        false => UNIX_EPOCH.checked_add(whole),
    }?;
    t.checked_add(Duration::from_nanos(nsec.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_file_somebody_holds_is_tried_again_for_a_while() {
        let tries = Cell::new(0);
        let held_for = |n: u32| {
            tries.set(0);
            patiently(|| {
                tries.set(tries.get() + 1);
                match tries.get() > n {
                    true => Ok(()),
                    false => Err(io::ErrorKind::PermissionDenied.into()),
                }
            })
        };
        assert!(held_for(2).is_ok());
        assert_eq!(tries.get(), 3);
        let e = held_for(u32::MAX).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tries.get(), 6);
        tries.set(0);
        let taken = patiently(|| {
            tries.set(tries.get() + 1);
            Err(io::ErrorKind::AlreadyExists.into())
        });
        assert!(taken.is_err());
        assert_eq!(tries.get(), 1);
    }

    #[test]
    fn host_time_never_overflows() {
        assert_eq!(host_time(0, 5), Some(UNIX_EPOCH + Duration::from_nanos(5)));
        assert_eq!(
            host_time(-1, 500_000_000),
            UNIX_EPOCH.checked_sub(Duration::from_millis(500))
        );
        for sec in [i64::MAX, i64::MIN] {
            let t = host_time(sec, 999_999_999);
            if cfg!(windows) {
                assert_eq!(t, None);
            }
        }
    }
}
