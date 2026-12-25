// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how old the state is that is read.
//!
//! `fs/` replays up to the newest flush it finds whole. What is newer is left out: the
//! entries, and what the btree nodes got after it. A program is told that its data is
//! stored only once a flush is on the disk (fs/journal/write.rs), so entries that were
//! never flushed are no loss. Going back by one flush is what a power cut or a disk pulled
//! out leaves, and no damage; that the newest was damaged later nobody can tell. Going back
//! further, or nobody can tell how far, is damage.

use crate::damage::devices_given;
use crate::left::{LastUse, Left};
use bcachefs_kernel::btree::journal_overlay::JournalPtr;
use bcachefs_kernel::c;
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::{CsumType, Jset, Sb, SbFieldClean};
use bcachefs_kernel::fs::{Fs, FsFlag};
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use bcachefs_kernel::os::bio::{Bio, BioBox, BioSubmit, Buffer, IoBuf, io_buf};
use bcachefs_kernel::sb::members::{DevIoRef, DevReadRefKind, sb_member};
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
    /// More than one flush newer than all that are replayed was left out, or may have been.
    pub older: Option<Older>,
    left: Left,
    /// When the last use began, 0 if no disk says it.
    mounted: u64,
    /// When the newest entry was written, 0 if none says it.
    written: u64,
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
    /// Of @fs, just opened from devices with the superblocks @sbs, as they are on the disks:
    /// the open puts the time of now in memory. A clean filesystem's journal is not read.
    pub fn of(fs: &Fs, sbs: &[&Sb]) -> Self {
        let mounted = last_mount(sbs);
        if fs.flags.get(FsFlag::clean_recovery) {
            let used = used_since_clean(fs, sbs);
            return Journal {
                left: if used { Left::InUse } else { Left::ShutDown },
                mounted,
                ..Journal::default()
            };
        }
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
        let times = keys
            .value()
            .all_replays()
            .filter(|(i, _)| i.csum_good)
            .map(|(i, _)| i.datetime());
        Journal {
            mounted,
            written: times.max().unwrap_or(0),
            ..Journal::new(&entries, &skipped(sbs), |newest| {
                missed(fs, &copies, newest)
            })
        }
    }

    pub fn last_use(&self) -> LastUse {
        LastUse::new(self.left, self.mounted, self.written)
    }

    /// Of @entries. One not replayed changes no answer, unless it is newer than all that
    /// are. @unused are the numbers no entry was ever written with; @missed gives what the
    /// open did not see that is newer than the entry it is asked for.
    fn new(entries: &[Entry], unused: &[Range<u64>], missed: impl FnOnce(u64) -> Missed) -> Self {
        if entries.is_empty() {
            return Journal::default();
        }
        let replayed = entries.iter().filter(|e| e.replayed).map(|e| e.seq).max();
        let newest = replayed.unwrap_or(0);
        let missed = missed(newest);
        let (mut flushes, mut found) = (missed.flushes, missed.others);
        let mut unclear = missed.unclear;
        for e in entries.iter().filter(|e| e.seq > newest) {
            found.insert(e.seq);
            if e.flush {
                flushes.insert(e.seq);
                unclear |= e.good;
            }
        }
        found.extend(&flushes);
        // each may have been a flush
        let absent = replayed.map_or(0, |n| absent(n, &found, unused));
        let gone = absent.saturating_add(flushes.len() as u64);
        unclear |= gone > 1 || (replayed.is_none() && gone != 0);
        Journal {
            unverified: entries.iter().filter(|e| e.replayed && !e.good).count(),
            older: unclear.then(|| Older {
                read: newest,
                seen: found.last().copied().unwrap_or(newest),
            }),
            left: if gone == 0 && !unclear {
                Left::InUse
            } else {
                Left::CutOff
            },
            mounted: 0,
            written: 0,
        }
    }
}

/// How many entries between @newest and the last of @found are neither there nor @unused:
/// one whose header is damaged is taken for empty space, and nothing is kept of it.
fn absent(newest: u64, found: &BTreeSet<u64>, unused: &[Range<u64>]) -> u64 {
    let last = found.last().copied().unwrap_or(newest);
    let mut known: Vec<_> = found
        .iter()
        .map(|&seq| seq..seq.saturating_add(1))
        .chain(unused.iter().cloned())
        .collect();
    known.sort_by_key(|r| r.start);
    let (mut next, mut absent) = (newest.saturating_add(1), 0_u64);
    for r in known {
        absent = absent.saturating_add(r.start.min(last).saturating_sub(next));
        next = next.max(r.end);
    }
    absent
}

/// The journal sequence numbers the superblocks @sbs say an earlier recovery skipped. The
/// open adds its own, in memory: not those.
fn skipped(sbs: &[&Sb]) -> Vec<Range<u64>> {
    sbs.iter()
        .filter_map(|sb| sb.field::<SbFieldJournalSeqBlacklist>())
        .flat_map(|f| f.start.iter().map(|r| r.start.get()..r.end.get()))
        .collect()
}

/// When the devices with the superblocks @sbs were last mounted: the oldest of the times, as
/// one may have been away since. 0 if there is none.
fn last_mount(sbs: &[&Sb]) -> u64 {
    sbs.iter()
        .filter_map(|&sb| sb_member(sb, sb.dev_idx.into()))
        .map(|m| m.last_mount.get())
        .filter(|&time| time != 0)
        .min()
        .unwrap_or(0)
}

/// Whether something was written to @fs after its superblocks @sbs were marked clean: the
/// mark is taken away only some seconds after a mount, and a disk pulled out before has lost
/// what was changed. `fs/` then reads the clean state, not the journal; the mark says where
/// the journal goes on.
fn used_since_clean(fs: &Fs, sbs: &[&Sb]) -> bool {
    let marks = sbs.iter().filter_map(|sb| sb.field::<SbFieldClean>());
    let Some(newest) = marks.map(|c| c.journal_seq.get()).max() else {
        return false;
    };
    fs.online_members().any(|ca| {
        let own = sbs.iter().find(|sb| sb.dev_idx == ca.dev_idx);
        let Some(member) = own.and_then(|&sb| sb_member(sb, ca.dev_idx.into())) else {
            return false;
        };
        let ring = ca.with_journal_ring(|r| r.buckets().to_vec());
        let last = member.last_journal_bucket.get() as usize;
        let mut newer = Missed::default();
        for b in [last, (last + 1) % ring.len().max(1)] {
            if let Some(mut data) = ring.get(b).and_then(|&nr| read_bucket(&ca, nr)) {
                newer.look(&mut data, &BTreeSet::new(), newest, fs);
            }
        }
        !newer.flushes.is_empty() || !newer.others.is_empty()
    })
}

/// What is newer than the newest entry replayed and was not kept by the open.
#[derive(Debug, Default)]
struct Missed {
    /// The numbers of the flushes that are not whole, or lack their magic.
    flushes: BTreeSet<u64>,
    /// And of what was never flushed.
    others: BTreeSet<u64>,
    /// A whole flush is there, which only damage before it can hide, or an entry that is
    /// damaged so that its number says nothing.
    unclear: bool,
    /// Checksums that were wrong.
    wrong: u32,
}

/// The wrong checksums looked at: a hostile journal can be full of them.
const MAX_WRONG: u32 = 8;

/// What the disks of @fs have that is newer than @newest and not in @kept, the places
/// of all entries the open kept, by number: `fs/` ends its look at a bucket where it does not
/// know the header, and keeps nothing of what is there and behind it. Entries fill a bucket,
/// then go on in the next one of the ring, so only there can it be.
fn missed(fs: &Fs, kept: &[(u64, &JournalPtr)], newest: u64) -> Missed {
    let mut missed = Missed::default();
    let (given, devices) = devices_given(fs);
    if given < devices {
        return missed; // said anyway, and the others may have a whole copy
    }
    for ca in fs.online_members() {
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
        for b in ends {
            if let Some(mut data) = ring.get(b).and_then(|&nr| read_bucket(&ca, nr)) {
                let kept = buckets.remove(&b).unwrap_or_default();
                missed.look(&mut data, &kept, newest, fs);
            }
        }
    }
    missed
}

impl Missed {
    /// Adds what @bucket has at other places than the @kept ones. Only a right checksum
    /// tells an entry without its magic from any other data, and only where the next entry
    /// should be is it asked for.
    fn look(&mut self, bucket: &mut [u8], kept: &BTreeSet<usize>, newest: u64, fs: &Fs) {
        let block = 512_usize << fs.block_bits();
        let mut expected = kept.is_empty().then_some(0);
        let mut at = 0;
        while let Some(place) = bucket.get_mut(at..) {
            let here = at;
            at += block;
            let Some(header) = cast_plain_mut::<Head<Jset>>(place) else {
                break;
            };
            let known = header.magic.get() == fs.jset_magic();
            let next = expected == Some(here);
            if !known && !next {
                continue;
            }
            header.magic.set(fs.jset_magic());
            let seq = header.seq.get();
            let flush = !header.no_flush() || header.last_seq.get() != 0;
            let entry = Jset::<Unvalidated>::from_bytes(place).ok();
            let end = entry.map(|j| here + (j.sectors(fs.block_bits()) << 9));
            if kept.contains(&here) {
                expected = end;
                continue;
            }
            if !next && seq <= newest {
                continue; // from before the ring came round
            }
            match entry.map_or(Sum::Wrong, |j| Sum::of(j, fs)) {
                Sum::Wrong | Sum::None if !known => continue,
                Sum::Right | Sum::None => {
                    expected = end;
                    at = end.unwrap_or(at).max(at);
                    self.unclear |= known && flush && seq > newest;
                }
                Sum::Wrong => {
                    self.wrong += 1;
                    self.unclear |= seq <= newest || self.wrong == MAX_WRONG;
                    if self.wrong >= MAX_WRONG {
                        return;
                    }
                }
            }
            if seq > newest {
                let of_its_kind = if flush {
                    &mut self.flushes
                } else {
                    &mut self.others
                };
                of_its_kind.insert(seq);
            }
        }
    }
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

    fn journal(entries: &[Entry], unused: &[(u64, u64)], missed: Missed) -> Journal {
        let unused: Vec<_> = unused.iter().map(|r| r.0..r.1).collect();
        Journal::new(entries, &unused, |_| missed)
    }

    const ONE_BACK: (Option<(u64, u64)>, Left) = (None, Left::CutOff);
    const NONE_BACK: (Option<(u64, u64)>, Left) = (None, Left::InUse);

    fn further(read: u64, seen: u64) -> (Option<(u64, u64)>, Left) {
        (Some((read, seen)), Left::CutOff)
    }

    #[test]
    fn one_flush_back_is_no_damage_and_more_is() {
        let flush = |seq| left_out(seq, BAD, true);
        let other = |seq| left_out(seq, GOOD, false);
        for (above, want) in [
            (vec![], NONE_BACK),
            // never flushed, whole or not
            (vec![other(16)], NONE_BACK),
            (vec![left_out(16, BAD, false)], NONE_BACK),
            // older than what is replayed
            (vec![flush(14)], NONE_BACK),
            (vec![flush(16)], ONE_BACK),
            (vec![other(16), other(17), flush(18), other(19)], ONE_BACK),
            (vec![flush(16), flush(17)], further(15, 17)),
            (vec![flush(16), other(17), flush(18)], further(15, 18)),
            // fs/ would have replayed it
            (vec![left_out(16, GOOD, true)], further(15, 16)),
        ] {
            let mut entries = vec![replayed(15, GOOD)];
            entries.extend(above);
            let got = journal(&entries, &[], Missed::default());
            let older = want.0.map(|(read, seen)| Older::new(read, seen));
            assert_eq!((got.older, got.left), (older, want.1), "{entries:?}");
            assert_eq!(got.unverified, 0);
        }
        let nothing = journal(&[flush(15)], &[], Missed::default());
        assert_eq!(nothing.older, Some(Older::new(0, 15)));
        assert_eq!(journal(&[], &[], Missed::default()), Journal::default());
    }

    #[test]
    fn only_a_replayed_entry_is_unverified() {
        for (entries, want) in [
            (vec![replayed(14, BAD), replayed(15, GOOD)], 1),
            (vec![replayed(14, BAD), replayed(15, BAD)], 2),
            (vec![replayed(15, GOOD), left_out(16, BAD, true)], 0),
        ] {
            let got = journal(&entries, &[], Missed::default());
            assert_eq!(got.unverified, want);
        }
    }

    #[test]
    fn a_missing_entry_may_have_been_a_flush() {
        let state = |above: &[u64], unused: &[(u64, u64)]| {
            let mut entries: Vec<_> = (13..=15).map(|seq| replayed(seq, GOOD)).collect();
            entries.extend(above.iter().map(|&seq| left_out(seq, GOOD, false)));
            let got = journal(&entries, unused, Missed::default());
            (got.older.map(|o| (o.read, o.seen)), got.left)
        };
        assert_eq!(state(&[17, 18], &[]), ONE_BACK, "16's header is destroyed");
        assert_eq!(state(&[16, 18], &[]), ONE_BACK);
        assert_eq!(state(&[18], &[]), further(15, 18));
        assert_eq!(state(&[17, 19], &[]), further(15, 19));
        assert_eq!(state(&[16, 17], &[]), NONE_BACK);
        // an earlier recovery went on past what a crash may have left
        assert_eq!(state(&[16, 4200, 4201], &[(17, 4200)]), NONE_BACK);
        assert_eq!(state(&[4200], &[(100, 4200), (16, 101)]), NONE_BACK);
        assert_eq!(state(&[16, 4200], &[(18, 4200)]), ONE_BACK);
        assert_eq!(state(&[4200, 4202], &[(16, 4200)]), ONE_BACK);
        assert_eq!(state(&[4200], &[(18, 4200)]), further(15, 4200));
        assert_eq!(state(&[u64::MAX], &[]), further(15, u64::MAX));
        // one missing below the newest is an error of the open
        let below = [replayed(13, GOOD), replayed(15, GOOD)];
        assert_eq!(journal(&below, &[], Missed::default()).left, Left::InUse);
    }

    #[test]
    fn what_the_open_missed_counts_too() {
        let missed = |flushes: &[u64], others: &[u64], unclear| Missed {
            flushes: flushes.iter().copied().collect(),
            others: others.iter().copied().collect(),
            unclear,
            wrong: 0,
        };
        for (above, missed, want) in [
            (vec![], missed(&[16], &[], false), ONE_BACK),
            // the gap is known then
            (vec![17], missed(&[16], &[], false), ONE_BACK),
            (vec![17], missed(&[], &[16], false), NONE_BACK),
            (vec![], missed(&[17], &[], false), further(15, 17)),
            (vec![], missed(&[16, 17], &[], false), further(15, 17)),
            (vec![], missed(&[], &[], true), further(15, 15)),
        ] {
            let mut entries = vec![replayed(15, GOOD)];
            entries.extend(above.iter().map(|&seq| left_out(seq, GOOD, false)));
            let said = format!("{above:?} {missed:?}");
            let got = journal(&entries, &[], missed);
            let older = got.older.map(|o| (o.read, o.seen));
            assert_eq!((older, got.left), want, "{said}");
        }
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
