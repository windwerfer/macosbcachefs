// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how old the state is that is read.
//!
//! `fs/` replays up to the newest flush it finds whole. What is newer is left out: the
//! entries, and what the btree nodes got after it. A program is told that its data is
//! stored only once a flush is on the disk (fs/journal/write.rs), so entries that were
//! never flushed are no loss. Going back by one flush is what a power cut or a disk pulled
//! out leaves, and no damage; that the newest was damaged later nobody can tell. Going back
//! further, or nobody can tell how far, is damage. That numbers are missing is not: what was
//! never flushed is often not there.

use crate::damage::devices_given;
use crate::left::{LastUse, Left};
use bcachefs_kernel::btree::journal_overlay::JournalPtr;
use bcachefs_kernel::c;
use bcachefs_kernel::data::checksum::csum_vstruct;
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::{CsumType, Jset, Sb, SbFieldClean};
use bcachefs_kernel::fs::{Fs, FsFlag};
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use bcachefs_kernel::os::bio::{Bio, BioBox, BioSubmit, Buffer, IoBuf, io_buf};
use bcachefs_kernel::sb::members::{DevIoRef, DevReadRefKind, sb_member};
use bcachefs_kernel::sb::members_format::Member;
use bcachefs_kernel::util::alloc::Flags;
use bcachefs_kernel::util::vstructs::{Head, SelfSized, Unvalidated, cast_plain, cast_plain_mut};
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
    /// flush has no last_seq either (write_prep()), and every flush has one. The open has
    /// decrypted it.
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
        let skipped = Skipped::of(sbs);
        if fs.flags.get(FsFlag::clean_recovery) {
            let used = used_since_clean(fs, sbs, &skipped);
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
        let written = times.max().unwrap_or(0);
        let last_read = last_read(keys.value().all_replays().map(|(i, j)| {
            let time = if i.csum_good { i.datetime() } else { 0 };
            (Entry::new(j, !i.ignored(), i.csum_good), time)
        }));
        Journal {
            mounted,
            written,
            ..Journal::new(&entries, &skipped, |known| {
                missed(fs, sbs, &copies, known, last_read)
            })
        }
    }

    pub fn last_use(&self) -> LastUse {
        LastUse::new(self.left, self.mounted, self.written)
    }

    /// Of @entries. One not replayed changes no answer, unless it is newer than all that
    /// are, and not @skipped; @missed gives what the open did not see of such.
    fn new(entries: &[Entry], skipped: &Skipped, missed: impl FnOnce(&Known) -> Missed) -> Self {
        if entries.is_empty() {
            return Journal::default();
        }
        let replayed = entries.iter().filter(|e| e.replayed).map(|e| e.seq).max();
        let newest = replayed.unwrap_or(0);
        let known = Known { newest, skipped };
        let missed = missed(&known);
        let unnumbered = missed.unnumbered;
        let (mut flushes, mut found) = (missed.flushes, missed.others);
        let mut unclear = missed.unclear;
        for e in entries.iter().filter(|e| known.newer(e.seq)) {
            found.insert(e.seq);
            if e.flush {
                flushes.insert(e.seq);
                unclear |= e.good;
            }
        }
        found.extend(&flushes);
        let lost = match missed.copies {
            true => flushes.len().max(unnumbered),
            false => flushes.len().saturating_add(unnumbered),
        };
        unclear |= lost > 1 || (replayed.is_none() && lost != 0);
        let cut_off = lost != 0 || unclear || (replayed.is_some() && known.any_missing(&found));
        Journal {
            unverified: entries.iter().filter(|e| e.replayed && !e.good).count(),
            older: unclear.then(|| Older {
                read: newest,
                seen: found.last().copied().unwrap_or(newest),
            }),
            left: if cut_off { Left::CutOff } else { Left::InUse },
            mounted: 0,
            written: 0,
        }
    }
}

/// The journal sequence numbers that an earlier recovery skipped, in order and apart: what
/// has one was lost then, and not in the last use.
struct Skipped(Vec<Range<u64>>);

impl Skipped {
    /// What the superblocks @sbs say. The open adds its own, in memory: not those.
    fn of(sbs: &[&Sb]) -> Self {
        let ranges = sbs
            .iter()
            .filter_map(|sb| sb.field::<SbFieldJournalSeqBlacklist>())
            .flat_map(|f| f.start.iter().map(|r| r.start.get()..r.end.get()));
        Skipped::new(ranges.collect())
    }

    fn new(mut ranges: Vec<Range<u64>>) -> Self {
        ranges.sort_by_key(|r| r.start);
        let mut apart: Vec<Range<u64>> = Vec::new();
        for r in ranges {
            match apart.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => apart.push(r),
            }
        }
        Skipped(apart)
    }

    /// The first number from @seq on that was not skipped.
    fn next(&self, seq: u64) -> u64 {
        let after = self.0.partition_point(|r| r.start <= seq);
        let last = after.checked_sub(1).and_then(|i| self.0.get(i));
        last.map_or(seq, |r| r.end.max(seq))
    }

    fn has(&self, seq: u64) -> bool {
        self.next(seq) != seq
    }
}

/// What tells whether an entry was lost with the last use.
struct Known<'a> {
    /// The newest entry that is read.
    newest: u64,
    skipped: &'a Skipped,
}

impl Known<'_> {
    fn newer(&self, seq: u64) -> bool {
        seq > self.newest && !self.skipped.has(seq)
    }

    /// Whether a number between the newest and the last of @found, which are all newer, is
    /// neither there nor skipped: one whose header is damaged is taken for empty space, and
    /// nothing is kept of it.
    fn any_missing(&self, found: &BTreeSet<u64>) -> bool {
        let mut next = self.newest.saturating_add(1);
        found.iter().any(|&seq| {
            let missing = self.skipped.next(next) < seq;
            next = seq.saturating_add(1);
            missing
        })
    }
}

/// What the superblock of the device @idx itself, one of @sbs, says of it.
fn own_member(sbs: &[&Sb], idx: u8) -> Option<Member> {
    let &own = sbs.iter().find(|sb| sb.dev_idx == idx)?;
    sb_member(own, idx.into())
}

/// When the devices with the superblocks @sbs were last mounted, 0 if nobody knows.
fn last_mount(sbs: &[&Sb]) -> u64 {
    let members = sbs
        .iter()
        .filter_map(|&sb| sb_member(sb, sb.dev_idx.into()));
    let times: Vec<_> = members.map(|m| m.last_mount.get()).collect();
    of_one_mount(&times)
}

/// The oldest of the @times at which each device was last mounted. 0 if they are not of one
/// mount: then a device was away, and none of them is that of the last use of all.
fn of_one_mount(times: &[u64]) -> u64 {
    const APART: u64 = 60; // seconds; one mount takes them one after another
    let first = times.iter().min().copied().unwrap_or(0);
    let last = times.iter().max().copied().unwrap_or(0);
    if last - first > APART { 0 } else { first }
}

/// When the newest of @entries that was replayed was written, of entries and their times: 0
/// if it does not say. Not the latest time of all: a clock can be set back during a use.
fn last_read(entries: impl Iterator<Item = (Entry, u64)>) -> u64 {
    let read = entries.filter(|(e, _)| e.replayed);
    read.max_by_key(|(e, _)| e.seq).map_or(0, |(_, time)| time)
}

/// Whether something was written to @fs after its superblocks @sbs were marked clean: the
/// mark is taken away only some seconds after a mount, and a disk pulled out before has lost
/// what was changed. `fs/` then reads the clean state, not the journal; the mark says where
/// the journal goes on. If a bucket cannot be read nobody can tell, and the answer is yes:
/// that gives a note, and no error, as the state that is read is whole.
fn used_since_clean(fs: &Fs, sbs: &[&Sb], skipped: &Skipped) -> bool {
    let marks = sbs.iter().filter_map(|sb| sb.field::<SbFieldClean>());
    let Some(newest) = marks.map(|c| c.journal_seq.get()).max() else {
        return false;
    };
    let (known, jsets) = (Known { newest, skipped }, Jsets::of(fs));
    fs.online_members().any(|ca| {
        let Some(member) = own_member(sbs, ca.dev_idx) else {
            return false;
        };
        let ring = ca.with_journal_ring(|r| r.buckets().to_vec());
        let last = member.last_journal_bucket.get() as usize;
        let since = member.last_mount.get();
        let ends = [last, last.saturating_add(1) % ring.len().max(1)];
        ends.iter().filter_map(|&b| ring.get(b)).any(|&bucket| {
            read(&ca, bucket, ca.bucket_bytes() as usize)
                .is_none_or(|mut data| jsets.any_written(&mut data, &known, since))
        })
    })
}

/// How the journal entries of a filesystem are told from other data.
struct Jsets<'a> {
    magic: u64,
    block_bits: u32,
    /// Without it no encrypted entry can be checked or read.
    fs: Option<&'a Fs>,
}

impl<'a> Jsets<'a> {
    fn of(fs: &'a Fs) -> Self {
        Jsets {
            magic: fs.jset_magic(),
            block_bits: fs.block_bits(),
            fs: Some(fs),
        }
    }

    /// In bytes; each entry begins with one.
    fn block(&self) -> usize {
        512 << self.block_bits
    }

    /// The number of the entry that @bucket begins with, 0 if its header is not known.
    fn first(&self, bucket: &[u8]) -> u64 {
        cast_plain::<Head<Jset>>(bucket)
            .filter(|h| h.magic.get() == self.magic)
            .map_or(0, |h| h.seq.get())
    }

    fn sum(&self, j: &Jset<Unvalidated>) -> Sum {
        let kind = j.csum_type();
        let can = self.fs.map_or_else(
            || kind.bytes().is_some() && !kind.is_encryption(),
            |fs| kind.valid(fs),
        );
        if kind == CsumType::none {
            Sum::None
        } else if can && csum_vstruct(self.fs, kind, j.nonce(), j) == j.csum {
            Sum::Right
        } else {
            Sum::Wrong
        }
    }

    /// Whether @bucket has an entry newer than what is @known, written at the time @since or
    /// later. An older one is left from a use before that one: a disk pulled out while it was
    /// still marked clean is written again from the mark on, and what the next use does not
    /// reach stays there for good.
    fn any_written(&self, bucket: &mut [u8], known: &Known, since: u64) -> bool {
        let mut sums = Sums::of(bucket);
        let mut at = 0;
        while let Some(place) = bucket.get_mut(at..) {
            at += self.block();
            let seq = self.first(place);
            if seq == 0 || !known.newer(seq) {
                continue;
            }
            let Ok(j) = Jset::<Unvalidated>::from_bytes_mut(place) else {
                continue;
            };
            if !sums.next(j, self).whole() {
                continue;
            }
            if self.time(j).is_some_and(|time| time >= since) {
                return true;
            }
        }
        false
    }

    /// When @j, which is whole, was written: 0 if it does not say, None if it cannot be read.
    /// The time is encrypted with the rest, so @j is decrypted after that.
    fn time(&self, j: &mut Jset<Unvalidated>) -> Option<u64> {
        let readable = self.fs.is_none_or(|fs| j.encrypt(fs).is_ok());
        readable.then(|| j.datetime())
    }
}

/// What the checksum of a journal entry says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sum {
    Right,
    Wrong,
    /// The entry has none.
    None,
    /// It was not calculated.
    Unread,
}

impl Sum {
    /// Nothing speaks against the entry.
    fn whole(self) -> bool {
        matches!(self, Sum::Right | Sum::None)
    }
}

/// The checksums of the entries of one bucket. Each block of a hostile one can begin an entry
/// that claims all the rest, so there is an end to them; the entries of any other fit twice.
struct Sums {
    /// In bytes.
    left: usize,
}

impl Sums {
    fn of(bucket: &[u8]) -> Self {
        Sums {
            left: bucket.len().saturating_mul(2),
        }
    }

    fn next(&mut self, j: &Jset<Unvalidated>, jsets: &Jsets) -> Sum {
        let Some(left) = self.left.checked_sub(j.bytes()) else {
            return Sum::Unread;
        };
        self.left = left;
        jsets.sum(j)
    }
}

/// What is newer than the newest entry replayed and was not kept by the open.
#[derive(Debug, Default)]
struct Missed {
    /// The numbers of the flushes that are not whole, or lack their magic.
    flushes: BTreeSet<u64>,
    /// Flushes without a number: the end of a write was there before its beginning, so an old
    /// header stands before new data. On several disks the most that one of them has.
    unnumbered: usize,
    /// There are several disks, so one without a number can be the copy of another.
    copies: bool,
    /// The numbers of what was never flushed.
    others: BTreeSet<u64>,
    /// A whole flush is there, which only damage before it can hide, or something cannot be
    /// read.
    unclear: bool,
}

/// The journal of one disk.
struct Ring<R> {
    /// How many buckets it has.
    buckets: usize,
    /// How many bytes one has.
    bytes: usize,
    /// The newest entry that the open found whole and that is not newer than what is read, its
    /// bucket and its number: all that is newer was written there or behind it.
    head: Option<(usize, u64)>,
    /// What was written before this time is from an earlier use, 0 if nobody can tell.
    since: u64,
    /// Gives a bucket's beginning, as many bytes as asked for.
    read: R,
}

/// The most buckets of a journal that are looked at. By default it has a 128th of a disk's,
/// and no more than fit into a quarter of the memory (dev_journal_alloc()); a superblock can
/// claim 2^31.
const MAX_BUCKETS: usize = 1 << 20;

/// How many buckets in a row whose first header is not known are read whole behind the last one
/// that can hold something newer. A disk that discards has nothing but such buckets there.
const BLANKS: usize = 4;

/// How many buckets in a row that begin with an older entry than the newest known one end the
/// search for a newer one. The buckets are filled in the order of the ring, so one would do, but
/// its number can be damaged, or the write that should have replaced it lost. fs/ reads as many
/// without a search (read_device()).
const OLD: usize = 32;

/// What the disks of @fs, with the superblocks @sbs, have that is newer than what is @known and
/// not in @kept, the places of all entries the open kept, by number; the newest of these was
/// @last_read then. `fs/` ends its look at a bucket where it does not know the header, and keeps
/// nothing of what is there and behind it. In a journal of more than 32 buckets it looks for the
/// newest one by halves, and one without a header sends it the wrong way: whole newer ones are
/// then not read.
fn missed(
    fs: &Fs,
    sbs: &[&Sb],
    kept: &[(u64, &JournalPtr)],
    known: &Known,
    last_read: u64,
) -> Missed {
    let (given, devices) = devices_given(fs);
    let mut missed = Missed {
        copies: devices > 1,
        ..Missed::default()
    };
    if given < devices {
        return missed; // said anyway, and the others may have a whole copy
    }
    let jsets = Jsets::of(fs);
    for ca in fs.online_members() {
        let ring = ca.with_journal_ring(|r| r.buckets().to_vec());
        // by the bucket's place in the ring, where in it the entries kept are, in bytes
        let mut places = BTreeMap::<usize, BTreeSet<usize>>::new();
        let dev = ca.dev_idx;
        let own = || kept.iter().filter(move |(_, p)| p.dev == dev);
        for (_, p) in own() {
            let bucket = places.entry(p.bucket as usize).or_default();
            bucket.insert((p.bucket_offset as usize) << 9);
        }
        let head = own()
            .filter(|(seq, p)| p.csum_good && *seq <= known.newest)
            .max_by_key(|(seq, _)| *seq);
        let mounted = own_member(sbs, dev).map_or(0, |m| m.last_mount.get());
        let ring = Ring {
            buckets: ring.len(),
            bytes: ca.bucket_bytes() as usize,
            head: head.map(|(seq, p)| (p.bucket as usize, *seq)),
            // if the last mount wrote nothing, what is there is from the use before it
            since: if last_read < mounted { 0 } else { mounted },
            read: |b: usize, bytes| read(&ca, *ring.get(b)?, bytes),
        };
        missed.search(ring, &places, known, &jsets);
    }
    missed
}

/// The buckets that can hold something newer than what is @known, by the number that each
/// begins with, 0 for none or one not looked at: they are filled in the order of the ring, so all
/// from the @head, or else the one that seems to be it, to the one after the last begun. One in
/// between that begins with nothing known may have lost its first header, and so may those behind
/// the last.
fn worth_reading(first: &[u64], head: Option<usize>, known: &Known) -> BTreeSet<usize> {
    let newest = known.newest;
    let begun = || first.iter().copied().enumerate().filter(|b| b.1 != 0);
    let later = || begun().filter(move |b| b.1 > newest);
    let seems = || {
        let old = begun().filter(|b| b.1 <= newest).max_by_key(|b| b.1);
        old.or_else(|| later().min_by_key(|b| b.1)).map(|b| b.0)
    };
    let Some(from) = head.filter(|&b| b < first.len()).or_else(seems) else {
        return BTreeSet::new();
    };
    let behind = |n: usize| (from + n) % first.len();
    let last = later().map(|b| (b.0 + first.len() - from) % first.len());
    let last = last.max().unwrap_or(0);
    let blank = |n: &usize| first.get(behind(last + n)) == Some(&0);
    let blanks = (1..BLANKS).take_while(blank).count();
    (0..=last + 1 + blanks).map(behind).collect()
}

impl Missed {
    /// Adds what is in @ring at other places than the @kept ones. From the head on the first
    /// block of each bucket is read, up to @OLD old ones in a row, and all of a bucket only if it
    /// can hold something newer. One without a header ends nothing: it can be space never written
    /// or a lost beginning. After an error nobody can tell, and a dying disk takes long for each:
    /// so it is the last read.
    fn search(
        &mut self,
        mut ring: Ring<impl FnMut(usize, usize) -> Option<IoBuf>>,
        kept: &BTreeMap<usize, BTreeSet<usize>>,
        known: &Known,
        jsets: &Jsets,
    ) {
        if ring.buckets > MAX_BUCKETS {
            self.unclear = true;
            return;
        }
        let (head, newest) = ring.head.unwrap_or_default();
        let mut first = vec![0; ring.buckets];
        let mut old = 0;
        for n in 1..=ring.buckets {
            let b = (head + n) % ring.buckets;
            let Some(block) = (ring.read)(b, jsets.block()) else {
                self.unclear = true;
                return;
            };
            let seq = jsets.first(&block);
            if let Some(first) = first.get_mut(b) {
                *first = seq;
            }
            old = if (1..newest).contains(&seq) {
                old + 1
            } else {
                0
            };
            if old == OLD {
                break;
            }
        }
        let none = BTreeSet::new();
        let mut unnumbered = 0;
        for b in worth_reading(&first, ring.head.map(|h| h.0), known) {
            let Some(mut data) = (ring.read)(b, ring.bytes) else {
                self.unclear = true;
                return;
            };
            unnumbered += self.look(
                &mut data,
                kept.get(&b).unwrap_or(&none),
                known,
                jsets,
                ring.since,
            );
        }
        self.unnumbered = self.unnumbered.max(unnumbered);
    }

    /// Adds what @bucket has at other places than the @kept ones, and gives the number of
    /// flushes without one. Only a right checksum tells an entry without its magic from any
    /// other data, and only where the next entry should be is it asked for. A whole one from
    /// before the time @since was not lost in the last use; one that gives no time may have been.
    fn look(
        &mut self,
        bucket: &mut [u8],
        kept: &BTreeSet<usize>,
        known: &Known,
        jsets: &Jsets,
        since: u64,
    ) -> usize {
        let mut unnumbered = 0;
        let mut sums = Sums::of(bucket);
        let mut expected = kept.is_empty().then_some(0);
        let mut at = 0;
        while let Some(place) = bucket.get_mut(at..) {
            let here = at;
            at += jsets.block();
            let Some(header) = cast_plain_mut::<Head<Jset>>(place) else {
                break;
            };
            let magic = header.magic.get() == jsets.magic;
            let next = expected == Some(here);
            if !magic && !next {
                continue;
            }
            header.magic.set(jsets.magic);
            let seq = header.seq.get();
            let no_flush = header.no_flush();
            // as in Entry::new(), but here it is as on the disk: encrypted, if anything is
            let last_seq = !header.csum_type().is_encryption() && header.last_seq.get() != 0;
            let entry = Jset::<Unvalidated>::from_bytes_mut(place).ok();
            let end = entry
                .as_ref()
                .map(|j| here + (j.sectors(jsets.block_bits) << 9));
            if kept.contains(&here) {
                expected = end;
                continue;
            }
            let newer = known.newer(seq);
            if !next && !newer {
                continue; // from before the ring came round, or an earlier recovery
            }
            let sum = entry.as_deref().map_or(Sum::Wrong, |j| sums.next(j, jsets));
            if !magic && sum != Sum::Right {
                continue;
            }
            if sum.whole() {
                at = end.unwrap_or(at).max(at);
                let time = entry.and_then(|j| jsets.time(j));
                let earlier = time.is_some_and(|time| time != 0 && time < since);
                if newer && earlier && sum == Sum::Right {
                    continue;
                }
            }
            if seq > known.newest && (sum.whole() || !newer) {
                expected = end;
            }
            if !newer {
                let lost = !sum.whole() && !known.skipped.has(seq);
                unnumbered += usize::from(lost);
                continue;
            }
            let flush = !no_flush || (sum != Sum::Right && last_seq);
            self.unclear |= magic && flush && sum != Sum::Wrong;
            let of_its_kind = if flush {
                &mut self.flushes
            } else {
                &mut self.others
            };
            of_its_kind.insert(seq);
        }
        unnumbered
    }
}

/// The first @bytes of @bucket of @ca as they are on the disk, if they can be read.
fn read(ca: &DevIoRef<DevReadRefKind>, bucket: u64, bytes: usize) -> Option<IoBuf> {
    let mut buf = io_buf(bytes, Flags::empty()).ok()?;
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

    fn journal(entries: &[Entry], ranges: &[(u64, u64)], missed: Missed) -> Journal {
        Journal::new(entries, &skipped(ranges), |_| missed)
    }

    fn skipped(ranges: &[(u64, u64)]) -> Skipped {
        Skipped::new(ranges.iter().map(|r| r.0..r.1).collect())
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
    fn missing_entries_are_the_note() {
        let state = |above: &[u64], ranges: &[(u64, u64)]| {
            let mut entries: Vec<_> = (13..=15).map(|seq| replayed(seq, GOOD)).collect();
            entries.extend(above.iter().map(|&seq| left_out(seq, GOOD, false)));
            let got = journal(&entries, ranges, Missed::default());
            (got.older.map(|o| (o.read, o.seen)), got.left)
        };
        assert_eq!(state(&[17, 18], &[]), ONE_BACK, "16's header is destroyed");
        assert_eq!(state(&[16, 18], &[]), ONE_BACK);
        assert_eq!(state(&[18], &[]), ONE_BACK);
        assert_eq!(state(&[17, 19], &[]), ONE_BACK);
        assert_eq!(state(&[16, 17], &[]), NONE_BACK);
        // an earlier recovery went on past what a crash may have left
        assert_eq!(state(&[16, 4200, 4201], &[(17, 4200)]), NONE_BACK);
        assert_eq!(state(&[4200], &[(100, 4200), (16, 101)]), NONE_BACK);
        assert_eq!(state(&[16, 4200], &[(18, 4200)]), ONE_BACK);
        assert_eq!(state(&[4200, 4202], &[(16, 4200)]), ONE_BACK);
        assert_eq!(state(&[4200], &[(18, 4200)]), ONE_BACK);
        assert_eq!(state(&[u64::MAX], &[]), ONE_BACK);
        assert_eq!(state(&[16, 17], &[(15, 18)]), NONE_BACK);
        // one missing below the newest is an error of the open
        let below = [replayed(13, GOOD), replayed(15, GOOD)];
        assert_eq!(journal(&below, &[], Missed::default()).left, Left::InUse);
    }

    /// @flushes and @others by number, and so many @unnumbered.
    fn found(flushes: &[u64], others: &[u64], unnumbered: usize) -> Missed {
        Missed {
            flushes: flushes.iter().copied().collect(),
            others: others.iter().copied().collect(),
            unnumbered,
            ..Missed::default()
        }
    }

    #[test]
    fn what_the_open_missed_counts_too() {
        let unclear = Missed {
            unclear: true,
            ..Missed::default()
        };
        let copies = |missed| Missed {
            copies: true,
            ..missed
        };
        for (above, missed, want) in [
            (vec![], found(&[16], &[], 0), ONE_BACK),
            // the gap is known then
            (vec![17], found(&[16], &[], 0), ONE_BACK),
            (vec![17], found(&[], &[16], 0), NONE_BACK),
            (vec![], found(&[17], &[], 0), ONE_BACK),
            (vec![], found(&[16, 17], &[], 0), further(15, 17)),
            (vec![], unclear, further(15, 15)),
            (vec![], found(&[], &[], 1), ONE_BACK),
            (vec![], found(&[], &[], 2), further(15, 15)),
            (vec![], found(&[16], &[], 1), further(15, 16)),
            // on another disk it can be the same
            (vec![], copies(found(&[16], &[], 1)), ONE_BACK),
            (vec![], copies(found(&[16, 17], &[], 1)), further(15, 17)),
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
    fn a_flush_lost_before_the_last_recovery_does_not_count() {
        // pulled out twice: 16 is from the first time
        let entries = [
            replayed(15, GOOD),
            left_out(16, BAD, true),
            left_out(4200, BAD, true),
        ];
        let state = |ranges: &[(u64, u64)]| {
            let got = journal(&entries, ranges, Missed::default());
            (got.older.map(|o| (o.read, o.seen)), got.left)
        };
        assert_eq!(state(&[(16, 4200)]), ONE_BACK);
        assert_eq!(state(&[]), further(15, 4200));
        assert_eq!(state(&[(16, 4201)]), NONE_BACK);
    }

    #[test]
    fn ranges_of_skipped_numbers_can_touch_and_overlap() {
        let all = skipped(&[(20, 30), (5, 8), (8, 10), (22, 25), (29, 31)]);
        assert_eq!(all.0, [5..10, 20..31]);
        for (seq, want) in [(4, 4), (5, 10), (9, 10), (10, 10), (20, 31), (31, 31)] {
            assert_eq!(all.next(seq), want, "{seq}");
        }
        assert_eq!(skipped(&[]).next(7), 7);
        assert_eq!(skipped(&[(7, u64::MAX)]).next(8), u64::MAX);
    }

    #[test]
    fn disks_mounted_at_different_times_give_none() {
        for (times, want) in [
            (vec![], 0),
            (vec![500], 500),
            (vec![500, 560, 501], 500),
            (vec![500, 561], 0),
            (vec![0, 500], 0),
        ] {
            assert_eq!(of_one_mount(&times), want, "{times:?}");
        }
    }

    const BLOCK: usize = 512;
    const BUCKET: usize = 8 * BLOCK;
    const CRC: CsumType = CsumType::crc32c_nonzero;
    const LOCKED: CsumType = CsumType::chacha20_poly1305_80;
    const JSETS: Jsets = Jsets {
        magic: 0x1234_5678,
        block_bits: 0,
        fs: None,
    };

    /// The journal entry @seq in a block, written at @time.
    fn jset(seq: u64, kind: CsumType, flush: bool, last_seq: u64, time: u64) -> IoBuf {
        let mut data = io_buf(BLOCK, Flags::empty()).unwrap();
        // an entry of one word, of the type datetime (JsetEntryType)
        data[40] = 2;
        data[56] = 1;
        data[60] = 12;
        data[64..72].copy_from_slice(&time.to_le_bytes());
        let h = cast_plain_mut::<Head<Jset>>(&mut data).unwrap();
        h.magic.set(JSETS.magic);
        h.seq.set(seq);
        h.set_csum_type(kind);
        h.set_no_flush(!flush);
        h.last_seq.set(last_seq);
        if !kind.is_encryption() {
            let j = Jset::<Unvalidated>::from_bytes(&data).unwrap();
            let sum = csum_vstruct(None, kind, j.nonce(), j);
            cast_plain_mut::<Head<Jset>>(&mut data).unwrap().csum = sum;
        }
        data
    }

    fn flush(seq: u64) -> IoBuf {
        jset(seq, CRC, true, 1, 0)
    }

    fn unflushed(seq: u64) -> IoBuf {
        jset(seq, CRC, false, 0, 0)
    }

    /// Not all of @entry is there.
    fn torn(mut entry: IoBuf) -> IoBuf {
        entry[70] ^= 1;
        entry
    }

    fn without_magic(mut entry: IoBuf) -> IoBuf {
        entry[16] ^= 1;
        entry
    }

    /// The bucket that begins with these @blocks.
    fn bucket(blocks: &[IoBuf]) -> IoBuf {
        let mut data = io_buf(BUCKET, Flags::empty()).unwrap();
        for (to, from) in data.chunks_mut(BLOCK).zip(blocks) {
            to.copy_from_slice(from);
        }
        data
    }

    /// What is found in @buckets, None for one that cannot be read, of which the open kept
    /// the first entry of those in @kept; and how many reads that took, of a block and of all.
    fn searched(
        buckets: &[Option<IoBuf>],
        kept: Range<usize>,
        newest: u64,
        ranges: &[(u64, u64)],
    ) -> (Missed, usize, usize) {
        searched_since(buckets, kept, newest, ranges, 0)
    }

    /// The same if the last use began at the time @since.
    fn searched_since(
        buckets: &[Option<IoBuf>],
        kept: Range<usize>,
        newest: u64,
        ranges: &[(u64, u64)],
        since: u64,
    ) -> (Missed, usize, usize) {
        let whole_ones = kept.clone().filter_map(|b| {
            let data = buckets[b].as_ref()?;
            let j = Jset::<Unvalidated>::from_bytes(data).ok()?;
            let seq = JSETS.first(data);
            (seq <= newest && JSETS.sum(j) == Sum::Right).then_some((seq, b))
        });
        let head = whole_ones.max().map(|(seq, b)| (b, seq));
        let (mut blocks, mut whole) = (0, 0);
        let mut missed = Missed::default();
        let ring = Ring {
            buckets: buckets.len(),
            bytes: BUCKET,
            head,
            since,
            read: |b: usize, bytes| {
                match bytes {
                    BUCKET => whole += 1,
                    _ => blocks += 1,
                }
                let from = buckets[b].as_ref()?;
                let mut data = io_buf(bytes, Flags::empty()).unwrap();
                data.copy_from_slice(&from[..bytes]);
                Some(data)
            },
        };
        let kept = kept.map(|b| (b, BTreeSet::from([0]))).collect();
        let known = Known {
            newest,
            skipped: &skipped(ranges),
        };
        missed.search(ring, &kept, &known, &JSETS);
        (missed, blocks, whole)
    }

    fn numbers(missed: &Missed) -> (Vec<u64>, Vec<u64>, usize, bool) {
        let list = |s: &BTreeSet<u64>| s.iter().copied().collect();
        (
            list(&missed.flushes),
            list(&missed.others),
            missed.unnumbered,
            missed.unclear,
        )
    }

    /// 64 buckets, the last of them written @newest: bucket n begins with the flush 100 + n.
    fn ring_of_64(newest: usize) -> Vec<Option<IoBuf>> {
        (0..64)
            .map(|b| match b <= newest {
                true => Some(bucket(&[flush(100 + b as u64)])),
                false => Some(bucket(&[])),
            })
            .collect()
    }

    #[test]
    fn a_whole_bucket_behind_a_blank_one_is_found() {
        for (newest, blank) in [(50, 48), (41, 40), (45, 44), (63, 62), (50, 10)] {
            let mut ring = ring_of_64(newest);
            ring[blank] = Some(bucket(&[]));
            let read = 100 + blank as u64 - 1;
            let (missed, blocks, whole) = searched(&ring, 0..blank, read, &[]);
            let want: Vec<_> = (read + 2..=100 + newest as u64).collect();
            assert_eq!(numbers(&missed), (want, vec![], 0, true), "{newest}");
            // and the blank ones behind the newest, unless it is the last of the ring
            let behind = if newest == 63 { 0 } else { BLANKS - 1 };
            // from the blank one to the end of the ring, and then the old ones
            let looked_at = (64 - blank + OLD).min(64);
            assert_eq!((blocks, whole), (looked_at, newest - blank + 3 + behind));
        }
    }

    #[test]
    fn a_healthy_ring_has_nothing_new() {
        // the second time round, with old ones behind the newest
        let mut round = ring_of_64(63);
        for (b, data) in round.iter_mut().enumerate().take(21) {
            *data = Some(bucket(&[flush(200 + b as u64)]));
        }
        for (ring, kept, newest, want) in [
            (ring_of_64(50), 0..51, 150, (13 + OLD, 1 + BLANKS)),
            (round, 0..21, 220, (OLD, 2)),
        ] {
            let (missed, blocks, whole) = searched(&ring, kept, newest, &[]);
            assert_eq!(numbers(&missed), (vec![], vec![], 0, false));
            assert_eq!((blocks, whole), want);
        }
        // another disk, never written to
        let (missed, blocks, whole) = searched(&[Some(bucket(&[]))], 0..0, 150, &[]);
        assert_eq!(numbers(&missed), (vec![], vec![], 0, false));
        assert_eq!((blocks, whole), (1, 0));
    }

    /// The ring is full, and its newest bucket at each place in turn.
    #[test]
    fn the_newest_bucket_is_found_behind_lost_ones_anywhere() {
        let old = OLD - 1;
        for (lost, blank) in [
            (1, true),
            (2, true),
            (40, true),
            (62, true),
            (1, false),
            (old, false),
        ] {
            for head in 0..64 {
                let mut ring = ring_of_64(63);
                for n in 0..64 {
                    let data = if n == 0 || n == lost + 1 {
                        flush(1000 + n as u64)
                    } else if n <= lost && blank {
                        io_buf(BLOCK, Flags::empty()).unwrap()
                    } else {
                        flush(936 + n as u64) // written the last time round
                    };
                    ring[(head + n) % 64] = Some(bucket(&[data]));
                }
                let (missed, blocks, _) = searched(&ring, head..head + 1, 1000, &[]);
                let want = (vec![1001 + lost as u64], vec![], 0, true);
                assert_eq!(numbers(&missed), want, "{lost} {blank} {head}");
                assert_eq!(blocks, (lost + 1 + OLD).min(64), "{lost} {blank} {head}");
            }
        }
    }

    #[test]
    fn a_whole_flush_inside_a_bucket_behind_a_blank_one_is_found() {
        for (behind, found) in [(1, true), (2, true), (BLANKS, true), (BLANKS + 1, false)] {
            let mut ring = ring_of_64(50);
            let blank = io_buf(BLOCK, Flags::empty()).unwrap();
            ring[50 + behind] = Some(bucket(&[blank, flush(153)]));
            let (missed, ..) = searched(&ring, 0..51, 150, &[]);
            let want = if found { vec![153] } else { vec![] };
            assert_eq!(numbers(&missed), (want, vec![], 0, found), "{behind}");
        }
    }

    #[test]
    fn a_damaged_old_number_does_not_hide_the_newest_bucket() {
        let mut ring = ring_of_64(50);
        ring[50] = Some(bucket(&[flush(148), flush(150), torn(flush(151))]));
        for number in [149, 150, 9999] {
            let mut old = flush(120);
            let header = cast_plain_mut::<Head<Jset>>(&mut old).unwrap();
            header.seq.set(number);
            ring[20] = Some(bucket(&[old]));
            let (missed, ..) = searched(&ring, 0..51, 150, &[]);
            assert_eq!(numbers(&missed), (vec![151], vec![], 0, false), "{number}");
        }
    }

    #[test]
    fn the_time_of_the_newest_entry_read_is_not_that_of_the_latest_clock() {
        // the clock was set back between 14 and 15
        let entries = [
            (replayed(14, GOOD), 5000),
            (replayed(15, GOOD), 1400),
            (left_out(16, GOOD, true), 9000),
        ];
        assert_eq!(last_read(entries.into_iter()), 1400);
        assert_eq!(last_read([].into_iter()), 0);
    }

    #[test]
    fn a_whole_flush_of_an_earlier_use_is_not_lost() {
        let at = |seq, time| jset(seq, CRC, true, 1, time);
        let blank = || io_buf(BLOCK, Flags::empty()).unwrap();
        for (what, second, want) in [
            ("earlier", vec![at(17, 499), at(18, 499)], (vec![], false)),
            ("since", vec![at(17, 500)], (vec![17], true)),
            ("both", vec![at(17, 499), at(18, 501)], (vec![18], true)),
            ("no time", vec![at(17, 0)], (vec![17], true)),
            ("cut off", vec![torn(at(17, 499))], (vec![17], false)),
            (
                "no checksum",
                vec![jset(17, CsumType::none, true, 1, 499)],
                (vec![17], true),
            ),
        ] {
            // the last use ended inside an entry of the one before
            let mut blocks = vec![at(15, 600), blank()];
            blocks.extend(second);
            let ring = [Some(bucket(&blocks))];
            let (missed, ..) = searched_since(&ring, 0..1, 15, &[], 500);
            let got = numbers(&missed);
            assert_eq!(got, (want.0, vec![], 0, want.1), "{what}");
        }
    }

    #[test]
    fn a_bucket_that_cannot_be_read_leaves_it_unclear() {
        let mut ring = ring_of_64(50);
        ring[20] = None;
        let (missed, blocks, whole) = searched(&ring, 0..51, 150, &[]);
        assert_eq!(numbers(&missed), (vec![], vec![], 0, true));
        assert_eq!((blocks, whole), (13 + 21, 0), "the disk may be dying");
    }

    #[test]
    fn an_impossible_number_of_buckets_is_not_read() {
        let mut missed = Missed::default();
        let ring = Ring {
            buckets: MAX_BUCKETS + 1,
            bytes: BUCKET,
            head: None,
            since: 0,
            read: |_: usize, _: usize| -> Option<IoBuf> { panic!("read") },
        };
        let known = Known {
            newest: 1,
            skipped: &skipped(&[]),
        };
        missed.search(ring, &BTreeMap::new(), &known, &JSETS);
        assert!(missed.unclear);
    }

    #[test]
    fn each_entry_counts_as_what_it_is() {
        let no_checksum = |flush, last_seq| jset(16, CsumType::none, flush, last_seq, 0);
        for (what, second, ranges, want) in [
            ("nothing", vec![], vec![], (vec![], vec![], 0, false)),
            (
                "torn",
                vec![torn(flush(16))],
                vec![],
                (vec![16], vec![], 0, false),
            ),
            (
                "whole",
                vec![flush(16)],
                vec![],
                (vec![16], vec![], 0, true),
            ),
            (
                "without its magic",
                vec![without_magic(flush(16))],
                vec![],
                (vec![16], vec![], 0, false),
            ),
            (
                "torn, and without its magic",
                vec![without_magic(torn(flush(16)))],
                vec![],
                (vec![], vec![], 0, false),
            ),
            (
                "never flushed",
                vec![unflushed(16), torn(unflushed(17))],
                vec![],
                (vec![], vec![16, 17], 0, false),
            ),
            (
                "its flag is wrong",
                vec![torn(jset(16, CRC, false, 3, 0))],
                vec![],
                (vec![16], vec![], 0, false),
            ),
            // what is read as last_seq is encrypted
            (
                "encrypted, never flushed",
                vec![jset(16, LOCKED, false, 0xdead_beef, 0)],
                vec![],
                (vec![], vec![16], 0, false),
            ),
            (
                "encrypted, torn",
                vec![jset(16, LOCKED, true, 0xdead_beef, 0)],
                vec![],
                (vec![16], vec![], 0, false),
            ),
            (
                "no checksum",
                vec![no_checksum(false, 0)],
                vec![],
                (vec![], vec![16], 0, false),
            ),
            (
                "no checksum, a flush",
                vec![no_checksum(true, 3)],
                vec![],
                (vec![16], vec![], 0, true),
            ),
            (
                "an old header before new data",
                vec![torn(flush(7))],
                vec![],
                (vec![], vec![], 1, false),
            ),
            (
                "torn before an earlier recovery",
                vec![torn(flush(7))],
                vec![(5, 10)],
                (vec![], vec![], 0, false),
            ),
            (
                "from the round before",
                vec![flush(7), torn(flush(8))],
                vec![],
                (vec![], vec![], 0, false),
            ),
            (
                "torn before the last recovery",
                vec![torn(flush(16)), without_magic(flush(4200))],
                vec![(16, 4200)],
                (vec![4200], vec![], 0, false),
            ),
            (
                "skipped by the last recovery",
                vec![flush(16), unflushed(17)],
                vec![(16, 4200)],
                (vec![], vec![], 0, false),
            ),
            (
                "many torn, none a flush",
                (16..23).map(|seq| torn(unflushed(seq))).collect(),
                vec![],
                (vec![], (16..23).collect(), 0, false),
            ),
        ] {
            let mut blocks = vec![flush(15)];
            blocks.extend(second);
            let ring = [Some(bucket(&blocks)), Some(bucket(&[]))];
            let (missed, ..) = searched(&ring, 0..1, 15, &ranges);
            assert_eq!(numbers(&missed), want, "{what}");
        }
    }

    #[test]
    fn the_checksums_of_a_bucket_have_an_end() {
        let endless = |flush| {
            let mut blocks: Vec<_> = (0..8).map(|n| jset(16 + n, CRC, flush, 0, 0)).collect();
            for (n, block) in blocks.iter_mut().enumerate() {
                let rest = BUCKET - n * BLOCK;
                cast_plain_mut::<Head<Jset>>(block)
                    .unwrap()
                    .set_u64s((rest - size_of::<Head<Jset>>()) / 8);
            }
            numbers(&searched(&[Some(bucket(&blocks))], 0..0, 15, &[]).0)
        };
        assert_eq!(endless(false), (vec![], (16..24).collect(), 0, false));
        assert_eq!(endless(true), ((16..24).collect(), vec![], 0, true));
        let j = flush(16);
        let j = Jset::<Unvalidated>::from_bytes(&j).unwrap();
        let mut sums = Sums {
            left: 2 * j.bytes(),
        };
        let mut next = || sums.next(j, &JSETS);
        assert!(next() == Sum::Right && next() == Sum::Right && next() == Sum::Unread);
    }

    #[test]
    fn only_what_the_last_use_wrote_says_that_a_clean_disk_was_used() {
        let at = |seq, time| jset(seq, CRC, false, 0, time);
        for (what, blocks, want) in [
            ("nothing", vec![], false),
            ("up to the mark", vec![at(15, 600)], false),
            ("after the mount", vec![at(15, 400), at(16, 500)], true),
            (
                "left from the use before",
                vec![at(15, 600), at(17, 499)],
                false,
            ),
            ("both", vec![at(17, 499), at(18, 501)], true),
            ("cut off", vec![torn(at(16, 600))], false),
            (
                "another filesystem's",
                vec![without_magic(at(16, 600))],
                false,
            ),
            ("skipped", vec![at(30, 600)], false),
        ] {
            let known = Known {
                newest: 15,
                skipped: &skipped(&[(20, 40)]),
            };
            let got = JSETS.any_written(&mut bucket(&blocks), &known, 500);
            assert_eq!(got, want, "{what}");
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
