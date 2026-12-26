// SPDX-License-Identifier: GPL-2.0
//! Failures, each with an exit code that stays stable: scripts and the
//! corpus tests tell a refusal from a crash by it.

use std::fmt;

/// What kind of failure ended a command. The code is the process exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Wrong arguments: read the usage line.
    Usage,
    /// The host side failed: the image file cannot be read, or the export
    /// directory cannot be written.
    HostIo,
    /// The image is not a filesystem this build reads: damaged, a future
    /// version, or a feature not supported yet.
    Open,
    /// A path inside the image does not exist, and no damage is known that can be why.
    NotFound,
    /// The filesystem opened, but reading metadata or data failed; or all of
    /// it was read, but part of what it was read from is damaged, so files
    /// may be missing or wrong.
    Read,
    /// The target does not take a name inside the image, or not beside another:
    /// what has it was left out, and no name was changed. Or macOS does not take the
    /// target of a symlink in a mount.
    Name,
    /// The output would pass the --max-output cap (a damaged image's claimed
    /// size, or a tree bigger than the default); nothing was written.
    TooBig,
}

impl Class {
    pub fn exit_code(self) -> i32 {
        match self {
            Class::Usage => 2,
            Class::HostIo => 3,
            Class::Open => 4,
            Class::NotFound => 5,
            Class::Read => 6,
            Class::Name => 7,
            Class::TooBig => 8,
        }
    }

    /// Every code a clean failure may exit with: anything else is a crash.
    pub const CODES: [i32; 7] = [2, 3, 4, 5, 6, 7, 8];
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub class: Class,
    pub msg: String,
}

impl Error {
    pub fn new(class: Class, msg: impl Into<String>) -> Self {
        Error {
            class,
            msg: msg.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable_and_distinct() {
        let all = [
            Class::Usage,
            Class::HostIo,
            Class::Open,
            Class::NotFound,
            Class::Read,
            Class::Name,
            Class::TooBig,
        ];
        let codes: Vec<i32> = all.iter().map(|c| c.exit_code()).collect();
        assert_eq!(codes, Class::CODES);
        assert!(!codes.contains(&0) && !codes.contains(&1) && !codes.contains(&101));
    }

    #[test]
    fn displays_its_message() {
        let e = Error::new(Class::Open, "image.img: not a bcachefs filesystem");
        assert_eq!(e.to_string(), "image.img: not a bcachefs filesystem");
        assert_eq!(e.class, Class::Open);
    }
}
