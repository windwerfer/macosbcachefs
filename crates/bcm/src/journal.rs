// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how old the state is that is read.
//!
//! `fs/` replays up to the newest flush it finds whole. What is newer is left out: the
//! entries, and what the btree nodes got after it. A program is told that its data is
//! stored only once a flush is on the disk (fs/journal/write.rs), so entries that were
//! never flushed are no loss, but a flush is: whether a power cut stopped its write, before
//! anybody was told, or it was damaged later, nothing on the disk says. A newer entry
//! proves neither, as writes on their way land in any order.

use crate::damage::devices_given;
use bcachefs_kernel::btree::journal_overlay::JournalPtr;
use bcachefs_kernel::c;
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::{CsumType, Jset, Sb};
use bcachefs_kernel::fs::Fs;
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use bcachefs_kernel::os::bio::{Bio, BioBox, BioSubmit, Buffer, IoBuf, io_buf};
use bcachefs_kernel::sb::members::{DevIoRef, DevReadRefKind};
use bcachefs_kernel::util::alloc::Flags;
use bcachefs_kernel::util::vstructs::{Head, SelfSized, Unvalidated, cast_plain_mut};
use std::collections::{BTreeMap, BTreeSet};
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
        let copies: Vec<_> = keys
            .value()
            .all_replays()
            .flat_map(|(i, j)| i.ptrs().iter().map(move |p| (j.seq.get(), p)))
            .collect();
        Journal::new(
            &entries,
            || skipped(sbs),
            |newest| hidden(fs, &copies, newest),
        )
    }

    /// Of @entries. One not replayed changes no answer, unless it is newer than all that
    /// are. @unused gives the numbers no entry was ever written with; @hidden, whether the
    /// open missed a flush newer than the entry it is asked for.
    fn new(
        entries: &[Entry],
        unused: impl FnOnce() -> Vec<Range<u64>>,
        hidden: impl FnOnce(u64) -> bool,
    ) -> Self {
        let newest = entries.iter().filter(|e| e.replayed).map(|e| e.seq).max();
        let above: Vec<_> = entries.iter().filter(|e| Some(e.seq) > newest).collect();
        let lost = above.iter().any(|e| e.flush)
            || newest.is_some_and(|n| gap(n, above.iter().map(|e| e.seq).collect(), unused))
            || hidden(newest.unwrap_or(0));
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

/// Whether a flush newer than @newest is on a disk of @fs that is not in @kept, the places
/// of all entries the open kept, by number: `fs/` ends its look at a bucket where it does not
/// know the header, and keeps nothing of what is there and behind it. Entries fill a bucket,
/// then go on in the next one of the ring, so only there can it be.
fn hidden(fs: &Fs, kept: &[(u64, &JournalPtr)], newest: u64) -> bool {
    let (given, devices) = devices_given(fs);
    if given < devices {
        return false; // said anyway, and the others may have a whole copy
    }
    fs.online_members().any(|ca| {
        let here = || kept.iter().filter(|(_, p)| p.dev == ca.dev_idx);
        let last = here().map(|(seq, _)| *seq).max().unwrap_or(0);
        let ring = ca.with_journal_ring(|r| r.buckets().to_vec());
        // by the bucket's place in the ring, where in it the entries kept are, in bytes
        let mut buckets = BTreeMap::<usize, BTreeSet<usize>>::new();
        for (_, p) in here() {
            let places = buckets.entry(p.bucket as usize).or_default();
            places.insert((p.bucket_offset as usize) << 9);
        }
        let ends: BTreeSet<_> = here()
            .filter(|(seq, _)| *seq >= last.min(newest))
            .map(|(_, p)| p.bucket as usize)
            .flat_map(|b| [b, (b + 1) % ring.len().max(1)])
            .collect();
        ends.iter().any(|b| {
            let data = ring.get(*b).and_then(|&nr| read_bucket(&ca, nr));
            let kept = buckets.remove(b).unwrap_or_default();
            data.is_some_and(|mut data| holds_a_newer_flush(&mut data, &kept, newest, fs))
        })
    })
}

/// Whether @bucket has a flush newer than @newest at another place than the @kept ones, or
/// one that may be: what is where the next entry should be, and is damaged.
fn holds_a_newer_flush(bucket: &mut [u8], kept: &BTreeSet<usize>, newest: u64, fs: &Fs) -> bool {
    let block = 512_usize << fs.block_bits();
    let mut next = if kept.is_empty() { Some(0) } else { None };
    for at in (0..bucket.len()).step_by(block) {
        let Some(place) = bucket.get_mut(at..) else {
            break;
        };
        let Some(header) = cast_plain_mut::<Head<Jset>>(place) else {
            break;
        };
        let known = header.magic.get() == fs.jset_magic();
        let expected = next == Some(at);
        if !known && !expected {
            continue;
        }
        // for the checksum: an entry that lost only its magic is one again
        header.magic.set(fs.jset_magic());
        let flush = !header.no_flush() || header.last_seq.get() != 0;
        let newer_flush = flush && header.seq.get() > newest;
        let entry = Jset::<Unvalidated>::from_bytes(place).ok();
        let end = entry.map(|j| at + (j.sectors(fs.block_bits()) << 9));
        if kept.contains(&at) {
            next = end;
            continue;
        }
        if known && newer_flush {
            return true;
        }
        if expected {
            match entry.map_or(Sum::Wrong, |j| Sum::of(j, fs)) {
                Sum::Right if newer_flush => return true,
                Sum::Right => next = end,
                // its number may be what is wrong
                Sum::Wrong if known => return true,
                Sum::Wrong | Sum::None => {}
            }
        }
    }
    false
}

/// What the checksum of a journal entry says.
enum Sum {
    Right,
    Wrong,
    None,
}

impl Sum {
    fn of(j: &Jset<Unvalidated>, fs: &Fs) -> Self {
        let kind = j.csum_type();
        if kind == CsumType::none {
            Sum::None
        } else if kind.valid(fs) && j.checksum(fs) == j.csum {
            Sum::Right
        } else {
            Sum::Wrong
        }
    }
}

/// @bucket of @ca as it is on the disk, if it can be read.
fn read_bucket(ca: &DevIoRef<DevReadRefKind>, bucket: u64) -> Option<IoBuf> {
    let mut buf = io_buf(ca.bucket_bytes() as usize, Flags::empty()).ok()?;
    let mut bio = BioBox::<Bio<Buffer<_>>>::new::<BchError, _>(
        Buffer::nr_vecs(&&mut *buf),
        c::req_op_REQ_OP_READ,
        |b| b.init_from(|bio| Ok(Buffer::fill(bio, &mut *buf))),
    )
    .ok()?;
    bio.submit_wait(ca.bdev(), ca.bucket_to_sector(bucket))
        .ok()?;
    drop(bio);
    Some(buf)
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
            let got = Journal::new(&entries, Vec::new, |_| false);
            assert_eq!(got, want, "{entries:?}");
        }
    }

    #[test]
    fn an_entry_missing_above_the_newest_replayed_may_have_been_a_flush() {
        let older = |above: &[u64], unused: &[(u64, u64)]| {
            let mut entries: Vec<_> = (13..=15).map(|seq| replayed(seq, GOOD)).collect();
            entries.extend(above.iter().map(|&seq| left_out(seq, GOOD, false)));
            let unused = || unused.iter().map(|r| r.0..r.1).collect();
            Journal::new(&entries, unused, |_| false).older.is_some()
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
        let got = Journal::new(&below, Vec::new, |_| false);
        assert_eq!(got, Journal::default());
    }

    #[test]
    fn a_flush_that_the_open_missed_is_looked_for_after_the_newest_replayed() {
        let entries = [replayed(14, GOOD), left_out(15, BAD, false)];
        let got = Journal::new(&entries, Vec::new, |newest| newest == 14);
        assert_eq!(got.older, Some(Older::new(14, 15)));
        assert!(!got.cut_off);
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
