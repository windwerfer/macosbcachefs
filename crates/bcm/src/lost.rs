// SPDX-License-Identifier: GPL-2.0
//! What there is against a file, in words and as a name for what is kept of it.

use crate::doubt::{Evidence, Verdict};
use bcm_core::error::Error;

/// What there is against a file.
#[derive(Default)]
pub struct Lost {
    /// How many bytes could not be read: zeroes in what is exported.
    pub unread: u64,
    /// The first reason for that.
    pub why: Option<Error>,
    /// Why the rest cannot be trusted. Where in it is not known.
    pub evidence: Evidence,
    /// Not all disks were given: what is against it may only mean that.
    pub disk_missing: bool,
}

impl Lost {
    pub fn verdict(&self) -> Option<Verdict> {
        if self.why.is_some() || self.evidence.damage.is_some() {
            Some(Verdict::Damaged)
        } else {
            let index = self.evidence.index.as_ref();
            index.map(|_| Verdict::Unverified)
        }
    }

    pub fn any(&self) -> bool {
        self.verdict().is_some()
    }

    fn damaged(&self) -> &'static str {
        match self.disk_missing {
            true => "damaged, or on the missing disk",
            false => "damaged",
        }
    }

    /// All reasons.
    pub fn reasons(&self) -> String {
        let index = self.evidence.index.iter();
        let mut why: Vec<_> = self.why.iter().map(Error::to_string).collect();
        why.extend(self.evidence.damage.iter().map(|d| d.why.clone()));
        why.extend(index.map(|i| {
            let damaged = self.damaged();
            format!("the index that leads to it is {damaged} ({i})")
        }));
        why.join("; ")
    }

    /// The report's line for the file, of which nothing is kept.
    pub fn skipped(&self) -> String {
        match self.verdict() {
            Some(Verdict::Damaged) => format!("{}: {}", self.damaged(), self.reasons()),
            _ => self.reasons(),
        }
    }

    /// And if what could be read of its @size bytes is in @part, beside where the
    /// file would be.
    pub fn kept(&self, size: u64, part: &str) -> String {
        let why = self.skipped();
        let certain = self.evidence.damage.is_none() && self.evidence.index.is_none();
        if certain {
            return format!(
                "{why}; {} of its {size} bytes are missing, the rest is in {part}, with zeroes in \
                 their place",
                self.unread
            );
        }
        let gone = self.evidence.damage.as_ref().map_or(0, |d| d.missing);
        let missing = match size.min(self.unread.saturating_add(gone)) {
            0 => String::new(),
            n => format!("up to {n} of its {size} bytes are missing, nobody can say where; "),
        };
        let may = match self.verdict() {
            Some(Verdict::Unverified) => "it is probably fine",
            _ => "some of it may be wrong or at a wrong place",
        };
        format!("{why}; {missing}what was read is in {part}, and {may}")
    }
}

/// The longest name a host takes: in UTF-16 units on Windows, else in bytes.
const MAX_NAME: usize = 255;

/// An ending longer than this is none, if the name has to be shortened.
const MAX_ENDING: usize = 32;

/// The name of a file called @name that is saved though it is not known to be
/// good; the @n-th to be tried. What cannot be verified still opens by its last
/// ending: `photo.unverified.jpg`, but `.bashrc.unverified`. One that would be too
/// long for this host is shortened before its ending.
pub fn saved_name(name: &str, verdict: Verdict, n: u32) -> String {
    let width: fn(char) -> usize = if cfg!(windows) {
        char::len_utf16
    } else {
        char::len_utf8
    };
    name_within(name, verdict, n, width)
}

/// saved_name() on a host where a character takes @width of MAX_NAME.
fn name_within(name: &str, verdict: Verdict, n: u32, width: fn(char) -> usize) -> String {
    let nth = if n == 1 {
        String::new()
    } else {
        format!("-{n}")
    };
    let of = |stem: &str, ending: &str| match verdict {
        Verdict::Damaged => format!("{stem}{ending}.incomplete{nth}"),
        Verdict::Unverified => format!("{stem}.unverified{nth}{ending}"),
    };
    let long = |s: &str| s.chars().map(width).sum::<usize>();

    let dots = name.len() - name.trim_start_matches('.').len();
    let ending = name[dots..].rfind('.').map(|at| dots + at);
    let ending = ending.filter(|at| at + 1 < name.len());
    let (mut stem, mut ending) = name.split_at(ending.unwrap_or(name.len()));
    if long(&of(stem, ending)) <= MAX_NAME {
        return of(stem, ending);
    }
    if long(ending) > MAX_ENDING {
        (stem, ending) = (name, "");
    }
    let mut left = MAX_NAME - long(&of("", ending));
    let end = stem.char_indices().find(|&(_, c)| {
        let fits = left.checked_sub(width(c));
        left = fits.unwrap_or(0);
        fits.is_none()
    });
    of(&stem[..end.map_or(stem.len(), |(at, _)| at)], ending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_verified_keeps_its_ending() {
        for (name, first, second) in [
            (
                "photo.jpg",
                "photo.unverified.jpg",
                "photo.unverified-2.jpg",
            ),
            ("README", "README.unverified", "README.unverified-2"),
            (".bashrc", ".bashrc.unverified", ".bashrc.unverified-2"),
            (".a.b", ".a.unverified.b", ".a.unverified-2.b"),
            ("..x", "..x.unverified", "..x.unverified-2"),
            ("a.tar.gz", "a.tar.unverified.gz", "a.tar.unverified-2.gz"),
            ("a.", "a..unverified", "a..unverified-2"),
            (
                "\u{e9}.\u{fc}",
                "\u{e9}.unverified.\u{fc}",
                "\u{e9}.unverified-2.\u{fc}",
            ),
        ] {
            assert_eq!(saved_name(name, Verdict::Unverified, 1), first);
            assert_eq!(saved_name(name, Verdict::Unverified, 2), second);
        }
        assert_eq!(saved_name("a.b", Verdict::Damaged, 1), "a.b.incomplete");
        assert_eq!(saved_name("a.b", Verdict::Damaged, 2), "a.b.incomplete-2");
    }

    #[test]
    fn a_name_too_long_with_what_is_added_is_cut_before_its_ending() {
        let bytes = |name: &str, n| name_within(name, Verdict::Unverified, n, char::len_utf8);
        let part = |name: &str, n| name_within(name, Verdict::Damaged, n, char::len_utf8);
        let name = format!("{}.jpg", "x".repeat(251));
        let x = |n| "x".repeat(n);
        assert_eq!(part(&name, 1), format!("{}.jpg.incomplete", x(240)));
        assert_eq!(part(&name, 2), format!("{}.jpg.incomplete-2", x(238)));
        assert_eq!(bytes(&name, 1), format!("{}.unverified.jpg", x(240)));
        assert_eq!(bytes(&name, 100), format!("{}.unverified-100.jpg", x(236)));
        // the longest that needs no cut, and what has no ending
        let whole = x(244);
        assert_eq!(part(&whole, 1), format!("{whole}.incomplete"));
        assert_eq!(part(&x(245), 1), format!("{whole}.incomplete"));
        let sentence = format!("Mr. {}", x(251));
        assert_eq!(bytes(&sentence, 1), format!("Mr. {}.unverified", x(240)));
    }

    #[test]
    fn a_name_is_cut_between_characters_and_as_long_as_the_host_allows() {
        // 2 bytes and one unit; 4 bytes and two units
        for (c, count, by_bytes, by_units) in [('\u{e9}', 125, 119, 125), ('\u{1f600}', 63, 59, 63)]
        {
            let name = format!("a{}.jpg", c.to_string().repeat(count));
            let cut = |n: usize| format!("a{}.jpg.incomplete", c.to_string().repeat(n));
            for (width, want) in [
                (char::len_utf8 as fn(char) -> usize, by_bytes),
                (char::len_utf16, by_units),
            ] {
                assert_eq!(name_within(&name, Verdict::Damaged, 1, width), cut(want));
            }
        }
        let units = "\u{1f600}".repeat(127);
        let got = name_within(&units, Verdict::Damaged, 1, char::len_utf16);
        assert_eq!(got, format!("{}.incomplete", "\u{1f600}".repeat(122)));
    }
}
