// SPDX-License-Identifier: GPL-2.0
//! What a file's extents say of damage that a read does not show: a lost or
//! misplaced one reads as a hole.

use bcm_core::error::{Class, Error, Result};

/// Why a file that could be read is damaged all the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doubt {
    pub why: String,
    /// The most bytes that can be missing.
    pub missing: u64,
}

/// An extent of a file, one that its inode counts; in sectors.
pub struct Extent {
    pub start: u64,
    pub end: u64,
    /// Space without data: preallocated.
    pub reserved: bool,
    /// It has a checksum or is compressed.
    pub encoded: bool,
}

/// What the inode of a file says of its extents.
pub struct Said {
    pub sectors: u64,
    /// Its count is not to be believed.
    pub sectors_dirty: bool,
    /// It was being cut short: data past its end is no damage.
    pub size_dirty: bool,
}

/// The extents of one file, added up.
#[derive(Default)]
pub struct Extents {
    /// The sector its size ends in, rounded up to a block.
    file_end: u64,
    upto: u64,
    found: u64,
    past: u64,
    unwritten: u64,
}

impl Extents {
    pub fn of_a_file_to(file_end: u64) -> Self {
        Extents {
            file_end,
            ..Extents::default()
        }
    }

    /// The next one, in their order.
    pub fn add(&mut self, e: &Extent) {
        // one can come again, after a transaction's restart
        if e.end <= self.upto {
            return;
        }
        self.upto = e.end;
        let sectors = e.end.saturating_sub(e.start);
        self.found = self.found.saturating_add(sectors);
        if !e.reserved {
            let past = e.end.saturating_sub(self.file_end.max(e.start));
            self.past = self.past.saturating_add(past);
        } else if e.encoded {
            // never made so: space is preallocated without a checksum
            self.unwritten = self.unwritten.saturating_add(sectors);
        }
    }

    pub fn doubt(&self, inode: &Said) -> Option<Doubt> {
        let counted = match inode.sectors_dirty {
            true => self.found,
            false => inode.sectors,
        };
        let past = if inode.size_dirty { 0 } else { self.past };
        let bytes = |sectors: u64| sectors.saturating_mul(512);
        let mut why = Vec::new();
        if counted != self.found {
            why.push(format!(
                "its inode counts {} bytes of data, and {} were found",
                bytes(counted),
                bytes(self.found)
            ));
        }
        if past != 0 {
            why.push(format!("{} bytes of data lie past its end", bytes(past)));
        }
        if self.unwritten != 0 {
            why.push(format!(
                "{} bytes with a checksum are marked as never written",
                bytes(self.unwritten)
            ));
        }
        let missing = counted
            .saturating_sub(self.found)
            .saturating_add(past)
            .saturating_add(self.unwritten);
        (!why.is_empty()).then(|| Doubt {
            why: why.join("; "),
            missing: bytes(missing),
        })
    }
}

/// What the image shows against a file that could be read.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    /// Something is wrong with the file itself.
    pub damage: Option<Doubt>,
    /// Why nobody can tell: what of the index that leads to it is damaged.
    pub index: Option<String>,
    /// It has data without a checksum: whether that is right nobody can tell
    /// either, but its owner wanted it so.
    pub unchecked: bool,
    /// What does not fit together, though that can be so with all data there.
    pub noted: Option<String>,
}

/// The index, when no part of it is tied to the rest: a journal that is damaged.
pub const ALL: &str = "all of it";

impl Evidence {
    /// @doubt, of the extents of a file. It counts only on an image that is known to
    /// be @damaged: on another a count can be wrong with all data there.
    pub fn of_the_extents(doubt: Option<Doubt>, damaged: bool) -> Self {
        let (damage, noted) = match doubt {
            Some(doubt) if !damaged => (None, Some(doubt.why)),
            doubt => (doubt, None),
        };
        Evidence {
            damage,
            noted,
            ..Evidence::default()
        }
    }

    /// That what is read from @btree cannot be believed.
    pub fn of_the_index(btree: &str) -> Self {
        Evidence {
            index: Some(btree.into()),
            ..Evidence::default()
        }
    }

    /// Both together.
    pub fn and(self, other: Evidence) -> Self {
        let damage = match (self.damage, other.damage) {
            (Some(a), Some(b)) => Some(Doubt {
                why: format!("{}; {}", a.why, b.why),
                missing: a.missing.saturating_add(b.missing),
            }),
            (a, b) => a.or(b),
        };
        Evidence {
            damage,
            index: self.index.or(other.index),
            unchecked: self.unchecked || other.unchecked,
            noted: self.noted.or(other.noted),
        }
    }

    pub fn verdict(&self) -> Option<Verdict> {
        match (&self.damage, &self.index) {
            (Some(_), _) => Some(Verdict::Damaged),
            (None, Some(_)) => Some(Verdict::Unverified),
            (None, None) => None,
        }
    }

    /// All reasons; @damaged is what to call the index.
    pub fn reasons(&self, damaged: &str) -> Vec<String> {
        let index = self.index.iter();
        let mut why: Vec<_> = self.damage.iter().map(|d| d.why.clone()).collect();
        why.extend(self.noted.clone());
        why.extend(index.map(|i| format!("the index that leads to it is {damaged} ({i})")));
        why
    }

    /// All reasons in one, for a command that does not ask for missing disks.
    pub fn why(&self) -> String {
        self.reasons("damaged, or not all of it could be read")
            .join("; ")
    }

    /// An error, if there is anything.
    pub fn refused(&self) -> Result<()> {
        match self.verdict() {
            Some(_) => Err(Error::new(Class::Read, self.why())),
            None => Ok(()),
        }
    }

    /// Whether it is found through a damaged index of the inodes.
    pub fn of_the_inodes(&self) -> bool {
        matches!(self.index.as_deref(), Some("inodes" | ALL))
    }

    /// Whether its inode, which says what kind of file it is, may be wrong.
    pub fn of_the_inode(&self) -> bool {
        self.damage.is_some() || self.index.as_deref() == Some("inodes")
    }
}

/// What a file is that is not known to be good. Told apart for the user: one
/// broken place in the index can stand for any number of good files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Its data cannot all be read, or is known not to be all.
    Damaged,
    /// It reads well, but what leads to it is damaged.
    Unverified,
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn said(sectors: u64) -> Said {
        Said {
            sectors,
            sectors_dirty: false,
            size_dirty: false,
        }
    }

    fn data(start: u64, end: u64) -> Extent {
        Extent {
            start,
            end,
            reserved: false,
            encoded: true,
        }
    }

    fn reserved(start: u64, end: u64, encoded: bool) -> Extent {
        Extent {
            reserved: true,
            encoded,
            ..data(start, end)
        }
    }

    /// What a file of 16 sectors with @extents gives.
    fn doubt(extents: &[Extent], said: &Said) -> Option<Doubt> {
        let mut all = Extents::of_a_file_to(16);
        extents.iter().for_each(|e| all.add(e));
        all.doubt(said)
    }

    #[test]
    fn a_whole_file_leaves_none() {
        let preallocated = [data(0, 8), reserved(8, 16, false), reserved(16, 24, false)];
        assert_eq!(doubt(&preallocated, &said(24)), None);
        assert_eq!(doubt(&[data(0, 4), data(12, 16)], &said(8)), None);
        assert_eq!(doubt(&[], &said(0)), None);
    }

    #[test]
    fn an_extent_that_comes_twice_counts_once() {
        let twice = [data(0, 8), data(0, 8), data(8, 16)];
        assert_eq!(doubt(&twice, &said(16)), None);
    }

    #[test]
    fn a_wrong_count_is_one_unless_the_inode_disowns_it() {
        let few = doubt(&[data(0, 8)], &said(24)).unwrap();
        assert_eq!(few.missing, 16 * 512);
        assert_eq!(
            few.why,
            "its inode counts 12288 bytes of data, and 4096 were found"
        );
        assert_eq!(doubt(&[data(0, 8)], &said(1)).unwrap().missing, 0);
        let disowned = Said {
            sectors_dirty: true,
            ..said(24)
        };
        assert_eq!(doubt(&[data(0, 8)], &disowned), None);
    }

    #[test]
    fn data_past_the_end_is_one_though_the_count_is_right() {
        const FAR: u64 = 1 << 50;
        for (moved, past) in [
            (data(16, 24), 8),
            (data(12, 20), 4),
            (data(FAR, FAR + 8), 8),
        ] {
            let extents = [data(0, 8), moved];
            let got = doubt(&extents, &said(16)).unwrap();
            assert_eq!(got.missing, past * 512);
            assert_eq!(
                got.why,
                format!("{} bytes of data lie past its end", past * 512)
            );
            let cut_short = Said {
                size_dirty: true,
                ..said(16)
            };
            assert_eq!(doubt(&extents, &cut_short), None);
        }
    }

    #[test]
    fn data_marked_as_never_written_is_one_if_it_has_a_checksum() {
        let got = doubt(&[data(0, 8), reserved(8, 16, true)], &said(16)).unwrap();
        assert_eq!(got.missing, 8 * 512);
        assert_eq!(
            got.why,
            "4096 bytes with a checksum are marked as never written"
        );
    }

    #[test]
    fn two_pieces_of_evidence_are_kept_both() {
        let damaged = |why: &str, missing| Evidence {
            damage: Some(Doubt {
                why: why.into(),
                missing,
            }),
            ..Evidence::default()
        };
        let index = Evidence::of_the_index("dirents");
        assert_eq!(Evidence::default().verdict(), None);
        assert_eq!(Evidence::default().refused(), Ok(()));
        assert_eq!(index.verdict(), Some(Verdict::Unverified));
        assert_eq!(index.refused().unwrap_err().class, Class::Read);

        let both = damaged("a", u64::MAX).and(damaged("b", 1)).and(index);
        assert_eq!(both.verdict(), Some(Verdict::Damaged));
        assert_eq!(both.damage.as_ref().unwrap().missing, u64::MAX);
        let said = both.refused().unwrap_err().msg;
        assert!(said.starts_with("a; b; the index that leads to it is "));
        assert!(said.ends_with(" (dirents)"), "{said}");
    }

    #[test]
    fn a_wrong_count_is_a_note_unless_the_image_is_known_to_be_damaged() {
        let few = || doubt(&[data(0, 8)], &said(24));
        let healthy = Evidence::of_the_extents(few(), false);
        assert_eq!(healthy.verdict(), None);
        assert_eq!(healthy.noted, few().map(|d| d.why));
        let damaged = Evidence::of_the_extents(few(), true);
        assert_eq!(damaged.verdict(), Some(Verdict::Damaged));
        assert_eq!(damaged.noted, None);
        let index = healthy.and(Evidence::of_the_index("inodes"));
        assert_eq!(index.reasons("damaged").len(), 2);
    }

    #[test]
    fn an_index_that_says_nothing_of_the_kind_of_a_file() {
        let bad = |index: &str| Evidence {
            index: Some(index.into()),
            ..Evidence::default()
        };
        assert!(bad("inodes").of_the_inode());
        assert!(!bad("extents").of_the_inode());
        assert!(!Evidence::default().of_the_inode());
    }
}
