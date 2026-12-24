// SPDX-License-Identifier: GPL-2.0
//! Which names a Windows filesystem cannot hold. Until the reversible
//! mapping of ../winbcachefs/docs/contracts/windows-semantics.md exists (phase 2), `export`
//! refuses such a name instead of changing it, so no file is written under a
//! name that is not its own.

use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not UTF-8, so no UTF-16 name exists for it yet.
    NotUtf8,
    /// A character Windows reserves: `<>:"/\|?*` or a control character.
    ReservedChar(char),
    /// A trailing dot or space, which Windows strips.
    TrailingDotOrSpace,
    /// A device name: CON, PRN, AUX, NUL, COM1-9, LPT1-9, with any extension.
    DeviceName,
    /// More than 255 UTF-16 code units.
    TooLong,
    /// Empty, `.` or `..`.
    Special,
    /// Equal, ignoring case, to another name in the same directory.
    CaseCollision(Vec<u8>),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::NotUtf8 => f.write_str("not UTF-8"),
            Problem::ReservedChar(c) => write!(f, "contains {c:?}, which export cannot write yet"),
            Problem::TrailingDotOrSpace => f.write_str("ends in a dot or a space"),
            Problem::DeviceName => f.write_str("is a name export cannot write yet"),
            Problem::TooLong => f.write_str("is longer than 255 UTF-16 units"),
            Problem::Special => f.write_str("is empty, `.` or `..`"),
            Problem::CaseCollision(other) => write!(
                f,
                "differs only in case from {}",
                crate::names::escape(other)
            ),
        }
    }
}

const DEVICES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_uppercase();
    if DEVICES.contains(&upper.as_str()) {
        return true;
    }
    ["COM", "LPT"].iter().any(|p| {
        upper.strip_prefix(p).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// The most UTF-16 units of a path on Windows, `\\?\` ones included.
const MAX_PATH: usize = 32_767;

/// Whether Windows can hold @path, by its length: the names are problem()'s.
pub fn holds_path(path: &[u8]) -> bool {
    // no byte makes more than one unit
    path.len() <= MAX_PATH || String::from_utf8_lossy(path).encode_utf16().count() <= MAX_PATH
}

/// Why Windows cannot hold @name, if it cannot.
pub fn problem(name: &[u8]) -> Option<Problem> {
    if name.is_empty() || name == b"." || name == b".." {
        return Some(Problem::Special);
    }
    let Ok(s) = std::str::from_utf8(name) else {
        return Some(Problem::NotUtf8);
    };
    if let Some(c) = s.chars().find(|&c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 32
    }) {
        return Some(Problem::ReservedChar(c));
    }
    if s.ends_with('.') || s.ends_with(' ') {
        return Some(Problem::TrailingDotOrSpace);
    }
    if is_device(s) {
        return Some(Problem::DeviceName);
    }
    if s.encode_utf16().count() > 255 {
        return Some(Problem::TooLong);
    }
    None
}

/// The first name in @names, in order, that Windows cannot hold beside the
/// others, and why. Case is compared by Unicode lowercase, a close stand-in
/// for NTFS's upcase table.
pub fn first_problem<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Option<(Vec<u8>, Problem)> {
    let mut seen: HashMap<String, &[u8]> = HashMap::new();
    for n in names {
        if let Some(p) = problem(n) {
            return Some((n.to_vec(), p));
        }
        let key = String::from_utf8_lossy(n).to_lowercase();
        if let Some(other) = seen.insert(key, n) {
            return Some((n.to_vec(), Problem::CaseCollision(other.to_vec())));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_names_pass() {
        for n in [
            "a",
            "file.txt",
            "Ünïcødé",
            "icon.d",
            "CONSOLE",
            "COM10",
            "a b",
            ".hidden",
        ] {
            assert_eq!(problem(n.as_bytes()), None, "{n}");
        }
        assert_eq!(problem("x".repeat(255).as_bytes()), None);
    }

    #[test]
    fn a_path_is_measured_in_utf16_units() {
        assert!(holds_path("x".repeat(32_767).as_bytes()));
        assert!(!holds_path("x".repeat(32_768).as_bytes()));
        assert!(holds_path("\u{e9}".repeat(32_767).as_bytes()));
        assert!(!holds_path("\u{1f600}".repeat(16_384).as_bytes()));
        assert!(!holds_path(&[0xff; 32_768]));
    }

    #[test]
    fn hostile_names_are_named() {
        assert_eq!(problem(b"bad\xff"), Some(Problem::NotUtf8));
        assert_eq!(problem(b"a:b"), Some(Problem::ReservedChar(':')));
        assert_eq!(problem(b"a\\b"), Some(Problem::ReservedChar('\\')));
        assert_eq!(problem(b"tab\t"), Some(Problem::ReservedChar('\t')));
        assert_eq!(problem(b"dot."), Some(Problem::TrailingDotOrSpace));
        assert_eq!(problem(b"space "), Some(Problem::TrailingDotOrSpace));
        for d in [
            "CON",
            "con",
            "nul.txt",
            "Com1",
            "LPT9.tar.gz",
            "AUX .x",
            "COM¹",
        ] {
            assert_eq!(problem(d.as_bytes()), Some(Problem::DeviceName), "{d}");
        }
        assert_eq!(problem("x".repeat(256).as_bytes()), Some(Problem::TooLong));
        assert_eq!(problem(b".."), Some(Problem::Special));
        assert_eq!(problem(b""), Some(Problem::Special));
    }

    #[test]
    fn case_collisions_are_found() {
        let names: [&[u8]; 3] = [b"Readme", b"other", b"README"];
        let (name, p) = first_problem(names).unwrap();
        assert_eq!(name, b"README");
        assert_eq!(p, Problem::CaseCollision(b"Readme".to_vec()));
        assert!(p.to_string().contains("Readme"));
        let fine: [&[u8]; 2] = [b"a", b"b"];
        assert_eq!(first_problem(fine), None);
    }

    #[test]
    fn problems_read_well() {
        assert_eq!(Problem::NotUtf8.to_string(), "not UTF-8");
        assert!(Problem::ReservedChar('?').to_string().contains("'?'"));
        for p in [
            Problem::TrailingDotOrSpace,
            Problem::DeviceName,
            Problem::TooLong,
            Problem::Special,
        ] {
            assert!(!p.to_string().is_empty());
        }
    }
}
