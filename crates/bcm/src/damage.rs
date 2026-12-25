// SPDX-License-Identifier: GPL-2.0
//! What `fs/` lost on the way. It reads on past damage: a key it finds
//! invalid is dropped, a btree node or a journal entry whose checksum is wrong
//! is used as it is, and the read succeeds. What it noted of that in its own
//! state is read here, so that no command ends well with an answer that may be
//! wrong.

use bcachefs_kernel::format::{Btree, CsumType, JsetEntryType, Sb, SbFieldExt};
use bcachefs_kernel::fs::{Fs, FsFlag};
use bcachefs_kernel::init::dev::SbHandle;
use bcachefs_kernel::journal::read::entry_type;
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::os::rcu;
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::sb::members::sb_member;
use bcachefs_kernel::sb::members_format::MemberErrorType;
use std::cell::Cell;
use std::ffi::CString;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::Ordering::Relaxed;

/// The btrees a superblock's lost data bits can name. A journal key's or a
/// root's btree ID can be up to 255: one dropped there is a repair of the
/// open, which Watch::new() notes whatever the ID.
const BTREES: u32 = u64::BITS;

/// The btrees that hold something on every filesystem ever mounted: the root
/// directory's inode, its lost+found, and subvolume 1 with its snapshot.
const NEVER_EMPTY: [Btree; 4] = [
    Btree::inodes,
    Btree::dirents,
    Btree::subvolumes,
    Btree::snapshots,
];

/// The btrees of which each file's nodes are looked at (origin.rs).
const TIED: [Btree; 5] = [
    Btree::extents,
    Btree::inodes,
    Btree::dirents,
    Btree::reflink,
    Btree::subvolumes,
];

/// Whether losing keys of @btree can change what bcm prints or writes, on a
/// filesystem of @devices devices (../winbcachefs/docs/agents/choices.md, 2026-12-22). A
/// btree this version doesn't know counts. @clean: it was shut down cleanly.
fn matters(btree: Btree, devices: u32, clean: bool) -> bool {
    match btree {
        // the changes of files that were cut off: none after a clean shutdown
        Btree::logged_ops => !clean,
        // the buckets' generations: a wrong one refuses the data, or takes a
        // stale cached copy for good, which is on another device than the data
        Btree::alloc | Btree::bucket_gens => devices > 1,
        // for writing, or for fsck
        Btree::lru
        | Btree::freespace
        | Btree::need_discard
        | Btree::backpointers
        | Btree::stripe_backpointers
        | Btree::bucket_to_stripe
        | Btree::accounting
        | Btree::quotas
        | Btree::deleted_inodes
        | Btree::snapshot_trees
        | Btree::subvolume_children
        | Btree::reconcile_work
        | Btree::reconcile_hipri
        | Btree::reconcile_pending
        | Btree::reconcile_scan
        | Btree::reconcile_work_phys
        | Btree::reconcile_hipri_phys
        | Btree::damage
        // bcm shows none
        | Btree::xattrs => false,
        _ => true,
    }
}

/// Whether losing keys of @btree can hide a name, or make a path lead elsewhere:
/// all but what only the data of files is found by. One this version doesn't know
/// can.
fn leads_to_names(btree: Btree) -> bool {
    !matches!(
        btree,
        Btree::extents
            | Btree::reflink
            | Btree::stripes
            | Btree::alloc
            | Btree::bucket_gens
            | Btree::logged_ops
    )
}

/// @btree's bit in a set of them; one past the last bit has the last, which
/// is no known btree's.
fn bit(btree: Btree) -> u64 {
    1 << btree.0.min(BTREES - 1)
}

/// What replaying the journal in memory went by.
#[derive(Debug, Default, PartialEq, Eq)]
struct Journal {
    /// Entries replayed whose checksum is wrong: their keys may be too.
    unverified: usize,
    /// An entry newer than all that are replayed was left out for its checksum,
    /// or isn't there at all, and the state before it is what is read. A write
    /// cut off by a power cut looks the same.
    torn: bool,
}

impl Journal {
    /// Of @entries, each as (seq, whether it is replayed, whether its checksum
    /// is right). One not replayed changes no answer, unless it is newer than
    /// all that are. @unused gives the numbers no entry was ever written with.
    fn new(entries: &[(u64, bool, bool)], unused: impl FnOnce() -> Vec<Range<u64>>) -> Self {
        let newest = entries.iter().filter(|e| e.1).map(|e| e.0).max();
        let above: Vec<_> = entries.iter().filter(|e| Some(e.0) > newest).collect();
        Journal {
            unverified: entries.iter().filter(|e| e.1 && !e.2).count(),
            torn: above.iter().any(|e| !e.2)
                || newest.is_some_and(|n| gap(n, above.iter().map(|e| e.0).collect(), unused)),
        }
    }
}

/// Whether an entry between @newest and the last of @above is missing: one
/// whose header is damaged is taken for empty space, and nothing is kept of it.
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

/// A device, and the superblock taken of it.
type Newest<'a> = (&'a CString, SbHandle);

/// Those of @devs that can be read. This reads every copy that the layout claims, up
/// to 61 of 32 MiB each: once for an open, not for each file.
fn newest<'a>(devs: &'a [CString], opts: &OptsGiven) -> Vec<Newest<'a>> {
    devs.iter()
        .filter_map(|d| Some((d, read_super_silent(d, &mut opts.clone()).ok()?)))
        .collect()
}

/// What the superblocks without a checksum are worth. Of those with one, `fs/` refuses
/// a damaged copy itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Superblocks {
    /// There is one.
    unchecked: bool,
    /// Two copies of one, equally new, do not say the same.
    differ: bool,
}

impl Superblocks {
    /// Of the @newest of each device, whose other copies are read with @opts.
    fn new(newest: &[Newest<'_>], opts: &OptsGiven) -> Self {
        let mut found = Superblocks::default();
        for (dev, newest) in newest {
            if newest.sb().csum_type() == CsumType::none {
                found.unchecked = true;
                found.differ |= copies_differ(dev, opts, newest);
            }
        }
        found
    }
}

/// Whether a copy of @newest, the superblock taken of @dev, has the same sequence
/// number and other contents: each write raises the number and writes all copies. One
/// that cannot be read is passed over, as the open does. The first copy has a fixed
/// place, whatever the layout in @newest says.
fn copies_differ(dev: &CString, opts: &OptsGiven, newest: &SbHandle) -> bool {
    let layout = &newest.sb().layout;
    let copies = layout.sb_offset.iter().take(layout.nr_superblocks.into());
    let first = u64::from(Sb::SECTOR);
    let others = copies.map(|at| at.get()).filter(|&at| at != first);
    std::iter::once(first).chain(others).any(|at| {
        let mut opts = opts.clone();
        opts.set_sb(at);
        read_super_silent(dev, &mut opts).is_ok_and(|mut copy| {
            let same_age = copy.sb().seq.get() == newest.sb().seq.get();
            // these two are each copy's own
            copy.sb_mut().offset = newest.sb().offset;
            copy.sb_mut().csum = newest.sb().csum;
            same_age && copy.sb_bytes() != newest.sb_bytes()
        })
    })
}

/// Follows what one open filesystem loses.
pub struct Watch {
    superblocks: Superblocks,
    /// The btrees that lost data before this open, a bit each.
    marked: u64,
    /// Opening the filesystem repaired something no btree's loss explains.
    repaired: bool,
    journal: Journal,
    /// The btrees without a root, a bit each.
    rootless: u64,
    /// The btrees with a node used in spite of an error, a bit each.
    unverified: Cell<u64>,
    /// The devices' checksum errors when the nodes were last looked at.
    checksums: Cell<i64>,
    /// A file was read that has data, but there is no btree of extents.
    extents_gone: Cell<bool>,
    /// The failed reads of each device before this open.
    failed_before: Vec<Failed>,
}

/// A device's index, and how many reads of it failed since it was formatted.
type Failed = (u32, u64);

/// How many reads failed since @before, of the devices that are @now there.
fn failed_since(before: &[Failed], now: &[Failed]) -> u64 {
    now.iter()
        .filter_map(|&(dev, count)| {
            let &(_, old) = before.iter().find(|b| b.0 == dev)?;
            Some(count.wrapping_sub(old))
        })
        .fold(0, u64::saturating_add)
}

impl Watch {
    /// Of @fs, just opened from @devs: before a read can add a repair of its own.
    pub fn new(fs: &Fs, devs: &[CString], opts: &OptsGiven) -> Self {
        // each btree that lost data is judged by itself, but a journal read
        // may have lost entries besides; a clean filesystem's isn't read
        let explained = fs.flags.get(FsFlag::clean_recovery)
            && (0..BTREES).any(|b| fs.btree_lost_data(Btree(b)));
        let newest = newest(devs, opts);
        let watch = Watch {
            superblocks: Superblocks::new(&newest, opts),
            marked: marked(&newest),
            repaired: fs.flags.get(FsFlag::errors_fixed) && !explained,
            journal: journal(fs, &newest),
            rootless: rootless(fs),
            unverified: Cell::new(0),
            checksums: Cell::new(checksum_errors(fs)),
            extents_gone: Cell::new(false),
            failed_before: failed_before(fs, &newest),
        };
        watch.look(fs);
        watch
    }

    /// To be called after each read: a node with an error is noted while it
    /// is in memory, which it need not stay.
    pub fn poll(&self, fs: &Fs) {
        if self.more_checksums(checksum_errors(fs)) {
            self.look(fs);
        }
    }

    /// Whether the @errors counted are others than when this was last asked.
    fn more_checksums(&self, errors: i64) -> bool {
        self.checksums.replace(errors) != errors
    }

    /// To be called for each file read, with the @sectors its inode counts.
    /// A filesystem without data has no extents either, so only a file that
    /// has some shows that they are gone: it would read as zeroes.
    pub fn file(&self, sectors: u64) {
        if sectors != 0 && self.root_is_gone(Btree::extents) {
            self.extents_gone.set(true);
        }
    }

    fn root_is_gone(&self, btree: Btree) -> bool {
        self.rootless & bit(btree) != 0
    }

    /// Whether the newest changes were left out, as after a power cut.
    pub fn torn(&self) -> bool {
        self.journal.torn
    }

    /// Whether a superblock has no checksum: what it says may be wrong.
    pub fn unchecked_superblock(&self) -> bool {
        self.superblocks.unchecked
    }

    /// What is wrong with the superblocks alone, for a filesystem that was not started,
    /// of which so many of so many @devices were @given.
    pub fn superblock_damage(&self, (given, devices): (usize, usize)) -> Option<Damage> {
        self.superblocks.differ.then(|| Damage {
            cause: cause(given, devices, false, true),
            found: Found {
                superblock: true,
                ..Found::default()
            },
        })
    }

    fn look(&self, fs: &Fs) {
        let rcu = rcu::read_lock();
        for (_, b) in fs.btree.cache.nodes.items_from(0, &rcu) {
            if b.hash_val() != 0 && b.flags.need_rewrite_error(Relaxed) {
                self.unverified
                    .set(self.unverified.get() | bit(b.c.btree()));
            }
        }
    }

    /// Whether data of @btree is lost by what was noted here.
    fn noted(&self, btree: Btree) -> bool {
        self.unverified.get() & bit(btree) != 0
            || (NEVER_EMPTY.contains(&btree) && self.root_is_gone(btree))
            || (btree == Btree::extents && self.extents_gone.get())
    }

    /// Whether something is lost that cannot be tied to single files, so that
    /// none can be trusted: a btree that all depend on or without its root, what
    /// the journal replayed, or the superblock. Data marked as lost before this open is not
    /// that: every node in use may be good.
    pub fn untied(&self, fs: &Fs) -> bool {
        let of_all = |b: Btree| {
            let root = self.root_is_gone(b) && NEVER_EMPTY.contains(&b);
            let extents = b == Btree::extents && self.extents_gone.get();
            let node = !TIED.contains(&b) && self.unverified.get() & bit(b) != 0;
            root || extents || node || fs.btree.cache.roots.error(b.0).is_some()
        };
        self.repaired
            || self.superblocks.differ
            || self.journal.unverified != 0
            || fs.flags.get(FsFlag::topology_error)
            || (0..BTREES)
                .map(Btree)
                .any(|b| matters_to(fs, b) && of_all(b))
    }

    /// What is lost so far, if it can matter to what was read; if something could not
    /// be read (@unread), that may be a missing device. It is asked for each file of an
    /// export, so it reads no device.
    pub fn damage(&self, fs: &Fs, unread: bool) -> Option<Damage> {
        self.look(fs);
        let lost_now = |b: Btree| self.noted(b) || fs.btree.cache.roots.error(b.0).is_some();
        let (given, devices) = devices_given(fs);
        let lost: Vec<Btree> = (0..BTREES)
            .map(Btree)
            .filter(|&b| matters_to(fs, b) && (fs.btree_lost_data(b) || lost_now(b)))
            .collect();
        let found = Found {
            superblock: self.superblocks.differ,
            repaired: self.repaired,
            journal: self.journal.unverified,
            failed_reads: failed_since(&self.failed_before, &failed_reads(fs)),
            other: [FsFlag::error, FsFlag::topology_error, FsFlag::emergency_ro]
                .into_iter()
                .any(|f| fs.flags.get(f)),
            btrees: lost.iter().map(|b| b.to_string()).collect(),
            names: lost.iter().any(|&b| leads_to_names(b)),
        };
        if !found.any() {
            return nothing_lost(given, devices, unread);
        }
        let earlier = |b: &Btree| self.marked & bit(*b) != 0;
        let new = found.superblock
            || found.repaired
            || found.journal != 0
            || found.failed_reads != 0
            || found.other
            || lost.iter().any(|b| !earlier(b) || lost_now(*b));
        Some(Damage {
            cause: cause(given, devices, lost.iter().any(earlier), new),
            found,
        })
    }
}

/// matters(), for @fs.
fn matters_to(fs: &Fs, btree: Btree) -> bool {
    let clean = fs.flags.get(FsFlag::clean_recovery);
    matters(btree, fs.nr_devices(), clean)
}

/// The failed reads of each device of @fs, with those before this open.
fn failed_reads(fs: &Fs) -> Vec<Failed> {
    fs.members()
        .map(|ca| {
            let count = ca.errors[MemberErrorType::read].load(Relaxed);
            (ca.dev_idx.into(), count as u64)
        })
        .collect()
}

/// The failed reads of each device of @fs that the newest superblock of @newest
/// counts: the open itself reads, and counts on in memory only. If none can be
/// read again, those until now.
fn failed_before(fs: &Fs, newest: &[Newest<'_>]) -> Vec<Failed> {
    let newest = newest.iter().max_by_key(|(_, h)| h.sb().seq.get());
    let on_disk = |dev| {
        let member = sb_member(newest?.1.sb(), dev)?;
        Some(member.errors[MemberErrorType::read].get())
    };
    failed_reads(fs)
        .into_iter()
        .map(|(dev, now)| (dev, on_disk(dev).unwrap_or(now)))
        .collect()
}

/// How many devices of @fs were given, and how many it has.
pub fn devices_given(fs: &Fs) -> (usize, usize) {
    (fs.online_members().count(), fs.members().count())
}

/// The btrees the superblocks say lost data before this open, which changes only the
/// copy in memory; a bit each.
fn marked(newest: &[Newest<'_>]) -> u64 {
    newest
        .iter()
        .filter_map(|(_, h)| h.sb().field::<SbFieldExt>().map(|e| e.btrees_lost_data()))
        .flat_map(|lost| (0..BTREES).filter(move |&b| lost.has(Btree(b))))
        .fold(0, |bits, b| bits | 1 << b)
}

/// The journal's part of @fs, just opened from the devices of @newest: a clean
/// filesystem's isn't read.
fn journal(fs: &Fs, newest: &[Newest<'_>]) -> Journal {
    let Some(keys) = fs.journal_keys_get() else {
        return Journal::default();
    };
    let entries: Vec<_> = keys
        .value()
        .all_replays()
        .map(|(i, j)| (j.seq.get(), !i.ignored(), i.csum_good))
        .collect();
    Journal::new(&entries, || skipped(newest))
}

/// The journal sequence numbers the superblocks say an earlier recovery skipped. The
/// open adds its own, in memory: not those.
fn skipped(newest: &[Newest<'_>]) -> Vec<Range<u64>> {
    let mut skipped = Vec::new();
    for (_, h) in newest {
        if let Some(f) = h.sb().field::<SbFieldJournalSeqBlacklist>() {
            skipped.extend(f.start.iter().map(|r| r.start.get()..r.end.get()));
        }
    }
    skipped
}

fn checksum_errors(fs: &Fs) -> i64 {
    fs.online_members()
        .map(|ca| ca.errors[MemberErrorType::checksum].load(Relaxed))
        .fold(0, i64::wrapping_add)
}

/// The btrees whose root is gone, a bit each: the open made up an empty one,
/// none being recorded.
fn rootless(fs: &Fs) -> u64 {
    if fs.flags.get(FsFlag::new_fs) {
        return 0;
    }
    let (mut keys, mut nodes) = (0, 0);
    if let Some(journal) = fs.journal_keys_get() {
        for (_, j) in journal.value().replays() {
            for e in j.start.iter() {
                if entry_type(e) == JsetEntryType::btree_keys && e.u64s() != 0 {
                    let level = if e.level == 0 { &mut keys } else { &mut nodes };
                    *level |= bit(Btree(e.btree_id.into()));
                }
            }
        }
    }
    let made_up = (0..Btree::NR)
        .map(Btree)
        .filter(|b| fs.btree_id_root(b.0).is_none_or(|b| b.is_fake()))
        .fold(0, |bits, b| bits | bit(b));
    gone(made_up, keys, nodes)
}

/// Of the btrees with a root @made_up, those that had one: every btree starts
/// without, all its @keys in the journal, until its first node is written.
/// Keys of @nodes, above the leaves, are in the journal only after that.
fn gone(made_up: u64, keys: u64, nodes: u64) -> u64 {
    made_up & (!keys | nodes)
}

/// What was found, for the line that names it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    /// The copies of a superblock without a checksum do not say the same.
    superblock: bool,
    /// The open repaired something no btree's loss explains.
    repaired: bool,
    /// Journal entries replayed with a wrong checksum.
    journal: usize,
    /// Reads of a device that failed, though another copy may have been good.
    failed_reads: u64,
    /// `fs/` met an inconsistency.
    other: bool,
    /// The btrees that lost data.
    btrees: Vec<String>,
    /// A name can be lost by that of the btrees.
    names: bool,
}

impl Found {
    fn any(&self) -> bool {
        self.superblock
            || self.repaired
            || self.journal != 0
            || self.failed_reads != 0
            || self.other
            || !self.btrees.is_empty()
    }

    /// Whether it can be why a name is not found.
    fn hides_names(&self) -> bool {
        self.names || self.superblock || self.repaired || self.journal != 0 || self.other
    }
}

impl fmt::Display for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.superblock {
            parts.push("the superblock: its copies differ".to_owned());
        }
        if self.repaired {
            parts.push("the journal or a btree root, see above".to_owned());
        }
        if self.journal != 0 {
            parts.push(format!("journal entries: {}", self.journal));
        }
        if self.failed_reads != 0 {
            parts.push(format!("failed reads of a disk: {}", self.failed_reads));
        }
        if self.other && parts.is_empty() && self.btrees.is_empty() {
            parts.push("an inconsistency, see above".to_owned());
        }
        if !self.btrees.is_empty() {
            parts.push(format!("btrees: {}", self.btrees.join(", ")));
        }
        write!(f, "{}", parts.join("; "))
    }
}

/// What to tell somebody who does not know bcachefs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// So many devices given, of so many.
    DeviceMissing(usize, usize),
    /// All of it was noted on the image before.
    Marked,
    /// Damage met now; whether some was noted on the image before.
    Damaged { marked: bool },
}

/// Without all its devices a filesystem looks damaged: whether it is shows
/// only once they are all given.
fn cause(given: usize, devices: usize, marked: bool, new: bool) -> Cause {
    if given < devices {
        Cause::DeviceMissing(given, devices)
    } else if marked && !new {
        Cause::Marked
    } else {
        Cause::Damaged { marked }
    }
}

/// What a filesystem that did not open from @devs may lack: nothing if they are
/// all its devices, as far as the superblock of one says.
pub fn missing_devices(devs: &[CString], opts: &OptsGiven) -> Option<String> {
    let devices = devs
        .iter()
        .find_map(|d| read_super_silent(d, &mut opts.clone()).ok())?
        .sb()
        .number_of_devices() as usize;
    (devs.len() < devices).then(|| {
        format!(
            "{}\nbcm: {}",
            missing_device(devs.len(), devices),
            give_all()
        )
    })
}

fn missing_device(given: usize, devices: usize) -> String {
    format!("a device of this filesystem is missing ({given} of {devices} found)")
}

/// What to say of a filesystem of which not all @devices were @given, though nothing
/// that was read shows a loss: what the others have that is newer is not known.
pub fn not_all_given(given: usize, devices: usize) -> Option<String> {
    (given < devices).then(|| {
        format!(
            "note: {}. Nothing read so far shows a loss, but if the filesystem was used later \
             without what you gave, this is an old state of it. {}",
            missing_device(given, devices),
            give_all()
        )
    })
}

/// What to do about a missing device.
pub fn give_all() -> String {
    format!(
        "Give all its image files together, joined by `{}`.",
        if cfg!(windows) { ';' } else { ':' }
    )
}

/// What to say when `fs/` lost nothing: something @unread may be on a device
/// that was not given.
fn nothing_lost(given: usize, devices: usize, unread: bool) -> Option<Damage> {
    (unread && given < devices).then(|| Damage {
        cause: Cause::DeviceMissing(given, devices),
        found: Found::default(),
    })
}

/// What is known of an image, for the end of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Healthy,
    Damaged,
    /// So many of its disks were given, of so many. What cannot be read then may be
    /// damaged, or on the others.
    DiskMissing(usize, usize),
}

/// Why an answer may be incomplete or wrong.
#[derive(Debug, PartialEq, Eq)]
pub struct Damage {
    cause: Cause,
    found: Found,
}

impl Damage {
    pub fn state(&self) -> State {
        match self.cause {
            Cause::DeviceMissing(given, devices) => State::DiskMissing(given, devices),
            _ => State::Damaged,
        }
    }

    /// What to say of a path that leads nowhere, for want of a name or as it goes on
    /// after a file, if this can be why.
    pub fn hides_names(&self) -> Option<&'static str> {
        self.found.hides_names().then_some(match self.cause {
            Cause::DeviceMissing(..) => "the missing disk may be why",
            _ => "the damage may be why",
        })
    }

    #[cfg(test)]
    pub fn of_a_missing_device() -> Self {
        Damage {
            cause: Cause::DeviceMissing(1, 2),
            found: Found::default(),
        }
    }

    #[cfg(test)]
    pub fn of_btrees(btrees: &[&str]) -> Self {
        Damage {
            cause: Cause::Damaged { marked: false },
            found: Found {
                btrees: btrees.iter().map(|&b| b.to_owned()).collect(),
                names: (0..BTREES)
                    .map(Btree)
                    .any(|b| leads_to_names(b) && btrees.contains(&b.to_string().as_str())),
                ..Found::default()
            },
        }
    }
}

/// What to do about damage, for somebody who is no programmer.
const ADVICE: &str = "Rescue your files first: `bcm export` copies the good ones, `bcm export \
                      --rescue` what can be saved of the others. Do not repair the disk before \
                      that, or use it on a Linux computer: this can remove the signs of the \
                      damage, and then nobody can tell which files are wrong. Keep the damaged \
                      original as it is, and repair only a copy.";

/// Two lines, so that with a command's own error it is three: what happened;
/// what to do, and what an expert asks for.
impl fmt::Display for Damage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MAY: &str = "files may be missing or wrong. What was read is still there.";
        const STAYS: &str = "stays until a repair.";
        match self.cause {
            Cause::DeviceMissing(given, devices) => write!(
                f,
                "{}: {MAY}\nbcm: {}",
                missing_device(given, devices),
                give_all()
            )?,
            Cause::Marked => write!(
                f,
                "the image is marked as having lost data earlier: {MAY} The mark {STAYS}\n\
                 bcm: {ADVICE}"
            )?,
            Cause::Damaged { marked } => {
                write!(f, "the image is damaged: {MAY}")?;
                if marked {
                    write!(f, " Its mark of data lost earlier {STAYS}")?;
                }
                write!(f, "\nbcm: {ADVICE}")?;
            }
        }
        if self.found.any() {
            write!(f, " (Damaged: {})", self.found)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_file_is_read_from_matters() {
        for b in [
            Btree::extents,
            Btree::inodes,
            Btree::dirents,
            Btree::reflink,
            Btree::subvolumes,
            Btree::snapshots,
            Btree::stripes,
            Btree(63),
        ] {
            assert!(matters(b, 1, true) && matters(b, 2, true), "{b}");
        }
    }

    #[test]
    fn what_only_writes_and_fsck_use_does_not() {
        for b in [Btree::lru, Btree::accounting, Btree::xattrs, Btree::damage] {
            assert!(!matters(b, 1, false) && !matters(b, 2, false), "{b}");
        }
    }

    #[test]
    fn only_what_finds_the_data_of_files_hides_no_name() {
        for b in [
            Btree::inodes,
            Btree::dirents,
            Btree::subvolumes,
            Btree::snapshots,
            Btree(63),
        ] {
            assert!(leads_to_names(b), "{b}");
        }
        for b in [Btree::extents, Btree::reflink, Btree::logged_ops] {
            assert!(!leads_to_names(b), "{b}");
        }
        assert_eq!(Damage::of_btrees(&["extents"]).hides_names(), None);
        assert_eq!(Damage::of_btrees(&["reflink"]).hides_names(), None);
        assert_eq!(Damage::of_a_missing_device().hides_names(), None);
        let lost = Damage::of_btrees(&["extents", "dirents"]);
        assert!(lost.hides_names().unwrap().contains("the damage may"));
        let elsewhere = Damage {
            cause: Cause::DeviceMissing(1, 2),
            ..lost
        };
        assert!(
            elsewhere
                .hides_names()
                .unwrap()
                .contains("missing disk may")
        );
        let found = |repaired, journal, other| Found {
            repaired,
            journal,
            other,
            ..Found::default()
        };
        assert!(!found(false, 0, false).hides_names());
        for found in [
            found(true, 0, false),
            found(false, 1, false),
            found(false, 0, true),
        ] {
            assert!(found.hides_names(), "{found}");
        }
    }

    #[test]
    fn copies_of_a_superblock_that_differ_are_damage() {
        let mut w = watch();
        assert_eq!(w.superblock_damage((1, 1)), None);
        w.superblocks.unchecked = true;
        assert!(w.unchecked_superblock());
        assert_eq!(w.superblock_damage((1, 1)), None);
        w.superblocks.differ = true;
        let damage = w.superblock_damage((1, 1)).unwrap();
        assert_eq!(damage.state(), State::Damaged);
        assert!(damage.hides_names().is_some());
        let said = damage.to_string();
        assert!(said.starts_with("the image is damaged: "), "{said}");
        assert!(
            said.ends_with(" (Damaged: the superblock: its copies differ)"),
            "{said}"
        );

        let said = w.superblock_damage((1, 2)).unwrap().to_string();
        assert!(said.starts_with("a device of this filesystem is missing (1 of 2 found): "));
        assert!(said.contains("Give all its image files together"), "{said}");
        assert!(said.ends_with("its copies differ)"), "{said}");
    }

    #[test]
    fn cut_off_changes_matter_unless_it_was_shut_down_cleanly() {
        assert!(matters(Btree::logged_ops, 1, false));
        assert!(!matters(Btree::logged_ops, 1, true));
    }

    #[test]
    fn only_reads_that_failed_since_the_open_count() {
        let before = [(0, 7), (1, 0), (2, u64::MAX)];
        assert_eq!(failed_since(&before, &before), 0, "history");
        assert_eq!(failed_since(&before, &[(0, 7), (1, 2)]), 2);
        assert_eq!(failed_since(&before, &[(2, 0), (0, 8)]), 2);
        assert_eq!(failed_since(&before, &[(3, 9)]), 0, "not known before");
        assert_eq!(failed_since(&[], &[]), 0);
        let found = Found {
            failed_reads: 2,
            ..Found::default()
        };
        assert!(found.any());
        assert_eq!(found.to_string(), "failed reads of a disk: 2");
    }

    #[test]
    fn bucket_generations_matter_where_there_can_be_a_cached_copy() {
        for b in [Btree::alloc, Btree::bucket_gens] {
            assert!(!matters(b, 1, true) && matters(b, 2, true), "{b}");
        }
    }

    #[test]
    fn only_a_replayed_entry_or_the_newest_counts() {
        let of = |unverified, torn| Journal { unverified, torn };
        let (good, bad) = (true, false);
        for (entries, want) in [
            (vec![], of(0, false)),
            (vec![(14, true, good), (15, true, good)], of(0, false)),
            (vec![(14, true, bad), (15, true, good)], of(1, false)),
            (vec![(14, true, bad), (15, true, bad)], of(2, false)),
            // left out: older than what is replayed, or never flushed
            (vec![(13, false, bad), (14, true, good)], of(0, false)),
            (vec![(14, true, good), (15, false, good)], of(0, false)),
            // the newest
            (vec![(14, true, good), (15, false, bad)], of(0, true)),
            (vec![(15, false, bad)], of(0, true)),
        ] {
            assert_eq!(Journal::new(&entries, Vec::new), want, "{entries:?}");
        }
    }

    #[test]
    fn an_entry_missing_above_the_newest_replayed_is_a_torn_one() {
        let torn = |above: &[u64], unused: &[(u64, u64)]| {
            let mut entries = vec![(13, true, true), (14, true, true), (15, true, true)];
            entries.extend(above.iter().map(|&seq| (seq, false, true)));
            let unused = || unused.iter().map(|r| r.0..r.1).collect();
            Journal::new(&entries, unused).torn
        };
        assert!(torn(&[17, 18], &[]), "16's header is destroyed");
        assert!(torn(&[16, 18], &[]));
        assert!(!torn(&[16, 17], &[]), "never flushed");
        assert!(!torn(&[], &[]), "nothing shows a lost last one");
        // an earlier recovery went on past what a crash may have left
        assert!(!torn(&[16, 4200, 4201], &[(17, 4200)]));
        assert!(!torn(&[4200], &[(100, 4200), (16, 101)]));
        assert!(torn(&[16, 4200], &[(18, 4200)]));
        assert!(torn(&[4200, 4202], &[(16, 4200)]));
        assert!(torn(&[u64::MAX], &[]));
        // one missing below the newest is an error of the open
        let below = [(13, true, true), (15, true, true)];
        assert!(!Journal::new(&below, Vec::new).torn);
    }

    fn watch() -> Watch {
        Watch {
            superblocks: Superblocks::default(),
            marked: 0,
            repaired: false,
            journal: Journal::default(),
            rootless: 0,
            unverified: Cell::new(0),
            checksums: Cell::new(3),
            extents_gone: Cell::new(false),
            failed_before: Vec::new(),
        }
    }

    #[test]
    fn a_file_with_data_shows_that_the_extents_are_gone() {
        let mut w = watch();
        w.file(8);
        assert!(!w.noted(Btree::extents), "their root is there");
        w.rootless = bit(Btree::extents);
        w.file(0);
        assert!(!w.noted(Btree::extents), "no file has any data");
        w.file(8);
        assert!(w.noted(Btree::extents));
        assert!(!w.noted(Btree::inodes));
    }

    #[test]
    fn a_btree_is_lost_by_an_unverified_node_or_without_a_root() {
        let mut w = watch();
        w.unverified.set(bit(Btree::dirents));
        w.rootless = bit(Btree::inodes) | bit(Btree::reflink);
        for (b, lost) in [
            (Btree::dirents, true),
            (Btree::inodes, true),
            (Btree::reflink, false),
            (Btree::snapshots, false),
        ] {
            assert_eq!(w.noted(b), lost, "{b}");
        }
    }

    #[test]
    fn the_nodes_are_looked_at_after_each_new_checksum_error() {
        let w = watch();
        let asked = [3, 4, 4, 6].map(|errors| w.more_checksums(errors));
        assert_eq!(asked, [false, true, false, true]);
    }

    #[test]
    fn something_unread_without_all_devices_is_a_missing_device() {
        assert_eq!(nothing_lost(2, 2, true), None);
        assert_eq!(nothing_lost(1, 2, false), None);
        let said = nothing_lost(1, 2, true).unwrap().to_string();
        let sep = if cfg!(windows) { ';' } else { ':' };
        assert_eq!(
            said,
            format!(
                "a device of this filesystem is missing (1 of 2 found): files may be missing or \
                 wrong. What was read is still there.\n\
                 bcm: Give all its image files together, joined by `{sep}`."
            )
        );
    }

    #[test]
    fn a_missing_device_is_said_also_when_nothing_is_lost() {
        assert_eq!(not_all_given(2, 2), None);
        let said = not_all_given(1, 2).unwrap();
        assert!(said.starts_with("note: a device of this filesystem is missing (1 of 2 found)."));
        assert!(said.contains("an old state of it. Give all its image files together"));
        assert_eq!(said.lines().count(), 1);
    }

    #[test]
    fn a_btree_still_in_the_journal_alone_is_not_gone() {
        let b = bit(Btree::inodes);
        assert_eq!(gone(b, 0, 0), b, "nothing left of it");
        assert_eq!(gone(b, b, 0), 0, "not written yet");
        assert_eq!(gone(b, b, b), b, "its nodes were written");
        assert_eq!(gone(b, bit(Btree::dirents), 0), b, "another's keys");
        assert_eq!(gone(0, 0, 0), 0);
        assert_eq!(bit(Btree(255)), 1 << 63);
    }

    #[test]
    fn a_missing_device_comes_before_damage_and_a_mark_is_told_apart() {
        use Cause::{Damaged, DeviceMissing, Marked};
        assert_eq!(cause(1, 2, true, true), DeviceMissing(1, 2));
        assert_eq!(cause(2, 2, true, false), Marked);
        assert_eq!(cause(1, 1, true, true), Damaged { marked: true });
        assert_eq!(cause(1, 1, false, true), Damaged { marked: false });
    }

    #[test]
    fn what_was_found_is_named_the_btrees_last() {
        let found = |repaired, journal, other, btrees: &[&str]| Found {
            repaired,
            journal,
            other,
            btrees: btrees.iter().map(|&b| b.to_owned()).collect(),
            ..Found::default()
        };
        assert!(!found(false, 0, false, &[]).any());
        for (got, want) in [
            (found(false, 0, true, &["inodes"]), "btrees: inodes"),
            (
                found(true, 2, false, &["inodes", "snapshots"]),
                "the journal or a btree root, see above; journal entries: 2; \
                 btrees: inodes, snapshots",
            ),
            (
                found(true, 0, true, &[]),
                "the journal or a btree root, see above",
            ),
            (found(false, 1, true, &[]), "journal entries: 1"),
            (found(false, 0, true, &[]), "an inconsistency, see above"),
        ] {
            assert!(got.any(), "{want}");
            assert_eq!(got.to_string(), want);
        }
    }

    #[test]
    fn the_message_says_what_happened_and_what_to_do_in_two_lines() {
        let said = |cause| {
            let d = Damage {
                cause,
                ..Damage::of_btrees(&["inodes"])
            };
            let lines: Vec<String> = d.to_string().lines().map(str::to_owned).collect();
            assert_eq!(lines.len(), 2, "{lines:?}");
            assert!(lines[0].contains("files may be missing or wrong"));
            assert!(lines[1].ends_with(" (Damaged: btrees: inodes)"));
            lines
        };
        let advised = |line: &str| {
            let at = |words: &str| line.find(words).unwrap();
            assert!(line.starts_with("bcm: Rescue your files first: "));
            assert!(at("`bcm export --rescue`") < at("Do not repair the disk before that"));
            assert!(at("remove the signs of the damage") < at("repair only a copy."));
        };
        let damaged = said(Cause::Damaged { marked: false });
        assert!(damaged[0].starts_with("the image is damaged: "));
        advised(&damaged[1]);
        assert!(!damaged[0].contains("mark"));

        let both = said(Cause::Damaged { marked: true });
        assert!(both[0].starts_with("the image is damaged: "));
        assert!(both[0].ends_with("mark of data lost earlier stays until a repair."));

        let marked = said(Cause::Marked);
        assert!(marked[0].contains("lost data earlier"));
        assert!(marked[0].ends_with("The mark stays until a repair."));
        advised(&marked[1]);

        let missing = said(Cause::DeviceMissing(1, 2));
        assert!(missing[0].contains("device of this filesystem is missing (1 of 2 found)"));
        assert!(missing[1].contains("all its image files"));
        assert!(!missing.concat().contains("the image is damaged"));
        assert!(!missing.concat().contains("repair"));
    }
}
