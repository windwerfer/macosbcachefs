// SPDX-License-Identifier: GPL-2.0
//! The files an export writes on the host.

use crate::host::{Host, Spot, refuses_name};
use crate::walk::host_shown;
use bcm_core::sparse::SparseFile;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;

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

/// @why, the file @spot removed, of which not enough could be read.
pub fn gone(host: &dyn Host, spot: &Spot, why: String) -> String {
    match host.remove(spot.dir.as_fd(), &spot.name) {
        Ok(()) => why,
        Err(e) => format!(
            "{why}; {} is INCOMPLETE and could not be removed ({e}): delete it",
            host_shown(&spot.path)
        ),
    }
}

/// An error if there is something at @to, or if its name can be none.
pub fn free(host: &dyn Host, to: &Spot) -> io::Result<()> {
    match host.id(to.dir.as_fd(), &to.name) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if refuses_name(&e) => Err(e),
        // what else is wrong, its use says
        Err(_) => Ok(()),
    }
}

/// @e, the file @spot removed, which it left incomplete.
pub fn removed(host: &dyn Host, spot: &Spot, e: io::Error) -> io::Error {
    match host.remove(spot.dir.as_fd(), &spot.name) {
        Ok(()) => e,
        Err(why) => io::Error::new(
            e.kind(),
            format!("{e}; the file is INCOMPLETE and could not be removed ({why}): delete it"),
        ),
    }
}
