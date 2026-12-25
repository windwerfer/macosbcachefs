// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how old the state is that is read.
//!
//! `fs/` replays up to the newest flush it finds whole. What is newer is left out: the
//! entries, and what the btree nodes got after it. A program is told that its data is
//! stored only once a flush is on the disk (fs/journal/write.rs), so entries that were
//! never flushed are no loss, but a flush is: whether a power cut stopped its write, before
//! anybody was told, or it was damaged later, nothing on the disk says. A newer entry
//! proves neither, as writes on their way land in any order.

use bcachefs_kernel::format::{Jset, Sb};
use bcachefs_kernel::fs::Fs;
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use std::fmt;
use std::ops::Range;

/// What replaying the journal in memory went by.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Journal {
    /// Entries replayed whose checksum is wrong: their keys may be too.
    pub unverified: usize,
    /// A flush newer than all that are replayed was left out, or may have been.
    pub older: Option<Older>,
    /// If none was: an entry was left out whose write was cut off, and that was no flush.
    pub cut_off: bool,
}

/// An older state than the newest that was on the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Older {
    /// The newest entry replayed, 0 if none is.
    read: u64,
    /// The newest seen.
    seen: u64,
}

impl Older {
    #[cfg(test)]
    pub fn new(read: u64, seen: u64) -> Self {
        Older { read, seen }
    }
}

impl fmt::Display for Older {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Older { read, seen } = self;
        write!(f, "journal entries left out: all after {read}")?;
        match seen > read {
            true => write!(f, ", the newest seen is {seen}"),
            false => Ok(()),
        }
    }
}

/// A journal entry that the open kept.
#[derive(Debug, Clone, Copy)]
struct Entry {
    seq: u64,
    replayed: bool,
    /// Its checksum is right.
    good: bool,
    flush: bool,
}

impl Entry {
    /// If its checksum is wrong, its flag alone proves nothing: what is written without a
    /// flush has no last_seq either (write_prep()), and every flush has one.
    fn new(j: &Jset, replayed: bool, good: bool) -> Self {
        Entry {
            seq: j.seq.get(),
            replayed,
            good,
            flush: !j.no_flush() || (!good && j.last_seq.get() != 0),
        }
    }
}

impl Journal {
    /// Of @fs, just opened from devices with the superblocks @sbs: a clean filesystem's
    /// is not read.
    pub fn of<'a>(fs: &Fs, sbs: impl Iterator<Item = &'a Sb>) -> Self {
        let Some(keys) = fs.journal_keys_get() else {
            return Journal::default();
        };
        let entries: Vec<_> = keys
            .value()
            .all_replays()
            .map(|(i, j)| Entry::new(j, !i.ignored(), i.csum_good))
            .collect();
        Journal::new(&entries, || skipped(sbs))
    }

    /// Of @entries. One not replayed changes no answer, unless it is newer than all that
    /// are. @unused gives the numbers no entry was ever written with.
    fn new(entries: &[Entry], unused: impl FnOnce() -> Vec<Range<u64>>) -> Self {
        let newest = entries.iter().filter(|e| e.replayed).map(|e| e.seq).max();
        let above: Vec<_> = entries.iter().filter(|e| Some(e.seq) > newest).collect();
        let lost = above.iter().any(|e| e.flush)
            || newest.is_some_and(|n| gap(n, above.iter().map(|e| e.seq).collect(), unused));
        Journal {
            unverified: entries.iter().filter(|e| e.replayed && !e.good).count(),
            older: lost.then(|| Older {
                read: newest.unwrap_or(0),
                seen: entries.iter().map(|e| e.seq).max().unwrap_or(0),
            }),
            cut_off: !lost && above.iter().any(|e| !e.good),
        }
    }
}

/// Whether an entry between @newest and the last of @above is missing: one
/// whose header is damaged is taken for empty space, and nothing is kept of it. It may
/// have been a flush.
fn gap(newest: u64, above: Vec<u64>, unused: impl FnOnce() -> Vec<Range<u64>>) -> bool {
    let missing = |mut known: Vec<Range<u64>>| {
        known.sort_by_key(|r| r.start);
        let mut next = newest.saturating_add(1);
        for r in known {
            if r.start > next {
                break;
            }
            next = next.max(r.end);
        }
        above.iter().any(|&seq| seq > next)
    };
    let found = || above.iter().map(|&seq| seq..seq.saturating_add(1));
    missing(found().collect()) && missing(found().chain(unused()).collect())
}

/// The journal sequence numbers the superblocks @sbs say an earlier recovery skipped. The
/// open adds its own, in memory: not those.
fn skipped<'a>(sbs: impl Iterator<Item = &'a Sb>) -> Vec<Range<u64>> {
    sbs.filter_map(|sb| sb.field::<SbFieldJournalSeqBlacklist>())
        .flat_map(|f| f.start.iter().map(|r| r.start.get()..r.end.get()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: bool = true;
    const BAD: bool = false;

    fn replayed(seq: u64, good: bool) -> Entry {
        Entry {
            seq,
            replayed: true,
            good,
            flush: true,
        }
    }

    fn left_out(seq: u64, good: bool, flush: bool) -> Entry {
        Entry {
            replayed: false,
            flush,
            ..replayed(seq, good)
        }
    }

    #[test]
    fn a_flush_left_out_is_an_older_state_and_another_entry_is_not() {
        let of = |unverified, older: Option<(u64, u64)>, cut_off| Journal {
            unverified,
            older: older.map(|(read, seen)| Older::new(read, seen)),
            cut_off,
        };
        for (entries, want) in [
            (vec![], of(0, None, false)),
            (
                vec![replayed(14, GOOD), replayed(15, GOOD)],
                of(0, None, false),
            ),
            (
                vec![replayed(14, BAD), replayed(15, GOOD)],
                of(1, None, false),
            ),
            (
                vec![replayed(14, BAD), replayed(15, BAD)],
                of(2, None, false),
            ),
            // older than what is replayed
            (
                vec![left_out(13, BAD, true), replayed(14, GOOD)],
                of(0, None, false),
            ),
            // never flushed
            (
                vec![replayed(14, GOOD), left_out(15, GOOD, false)],
                of(0, None, false),
            ),
            (
                vec![replayed(14, GOOD), left_out(15, BAD, false)],
                of(0, None, true),
            ),
            (
                vec![replayed(14, GOOD), left_out(15, BAD, true)],
                of(0, Some((14, 15)), false),
            ),
            // a newer entry that is whole does not prove that the flush was
            (
                vec![
                    replayed(14, GOOD),
                    left_out(15, BAD, true),
                    left_out(16, GOOD, false),
                ],
                of(0, Some((14, 16)), false),
            ),
            (vec![left_out(15, BAD, true)], of(0, Some((0, 15)), false)),
        ] {
            assert_eq!(Journal::new(&entries, Vec::new), want, "{entries:?}");
        }
    }

    #[test]
    fn an_entry_missing_above_the_newest_replayed_may_have_been_a_flush() {
        let older = |above: &[u64], unused: &[(u64, u64)]| {
            let mut entries: Vec<_> = (13..=15).map(|seq| replayed(seq, GOOD)).collect();
            entries.extend(above.iter().map(|&seq| left_out(seq, GOOD, false)));
            let unused = || unused.iter().map(|r| r.0..r.1).collect();
            Journal::new(&entries, unused).older.is_some()
        };
        assert!(older(&[17, 18], &[]), "16's header is destroyed");
        assert!(older(&[16, 18], &[]));
        assert!(!older(&[16, 17], &[]), "never flushed");
        assert!(!older(&[], &[]), "nothing shows a lost last one");
        // an earlier recovery went on past what a crash may have left
        assert!(!older(&[16, 4200, 4201], &[(17, 4200)]));
        assert!(!older(&[4200], &[(100, 4200), (16, 101)]));
        assert!(older(&[16, 4200], &[(18, 4200)]));
        assert!(older(&[4200, 4202], &[(16, 4200)]));
        assert!(older(&[u64::MAX], &[]));
        // one missing below the newest is an error of the open
        let below = [replayed(13, GOOD), replayed(15, GOOD)];
        assert_eq!(Journal::new(&below, Vec::new), Journal::default());
    }

    #[test]
    fn what_was_left_out_is_named_by_its_numbers() {
        let said = |read, seen| Older::new(read, seen).to_string();
        assert_eq!(
            said(4, 8),
            "journal entries left out: all after 4, the newest seen is 8"
        );
        assert_eq!(said(4, 4), "journal entries left out: all after 4");
    }
}
