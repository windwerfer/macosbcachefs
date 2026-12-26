// SPDX-License-Identifier: GPL-2.0
//! `export`: the tree below a directory of the image, written to the host.

use crate::doubt::{Evidence, Verdict};
use crate::ending::Good;
use crate::host::{Dirs, Host, Id, Spot, id_of, refuses_name, set_link_time, set_mode, set_time};
use crate::lost::{Lost, saved_name};
use crate::out::{Out, free, gone, is_full, removed, written};
use crate::plan::{Plan, Planned, TOP};
use crate::report::Report;
use crate::rescue::{Stepped, salvage};
use crate::walk::{
    Tree, below, follow, host_shown, kind, mode, name_unreached, of, other_kind, pieces, shown,
    walk,
};
use crate::{advice, host, within_limit};
use bcm_core::error::{Class, Error, Result};
use bcm_core::listing::{Kind, join};
use bcm_core::names::{escape, shorten};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// How to export.
#[derive(Clone, Copy)]
pub struct How {
    /// The most to write, in bytes.
    pub max_output: u64,
    /// Save what can be read of the files not known to be good, and leave out the
    /// others, which an export before gave.
    pub rescue: bool,
    /// Those too.
    pub all: bool,
}

impl How {
    /// Whether the good files are wanted.
    fn good(&self) -> bool {
        !self.rescue || self.all
    }
}

/// The tree below @path, into @dir. A name that the target does not take, or
/// holds for the same as one before it, is left out alone, with all below it, and
/// said. Special files are left out, and each one is said. What cannot be read is
/// noted in @report, and the rest is exported; at
/// the end all that is not there, or not whole, goes to a list.
/// A damaged file is not exported, or to be rescued under the name of a part.
/// Links come last, so that nothing is ever written with one in place; the modes
/// and times of directories after them.
/// The sizes of all files are checked first too: more than @max_output exports
/// nothing, but of a damaged image a single file with more is left out, as its
/// size may be the damage. If only what is not good is to be saved, that alone
/// counts, and what is past the limit is left out.
pub fn export(
    img: &dyn Tree,
    target: &dyn Host,
    path: &[Vec<u8>],
    dir: &Path,
    how: How,
    report: &mut Report<'_>,
) -> Result<()> {
    let max_output = how.max_output;
    let mut plan = planned(img, path, report).inspect_err(|e| {
        if matches!(e.class, Class::Read | Class::NotFound) {
            report.nothing_copied();
        }
    })?;
    let damaged = report.any_unread() || img.damaged();
    if damaged && how.good() {
        let large = |e: &&Planned| e.kind == Kind::File && e.inode.bi_size > max_output;
        let large: Vec<_> = plan.entries().filter(large).map(|e| e.nth).collect();
        for nth in large {
            let why = past_limit(plan.get(nth).inode.bi_size, max_output, max_output);
            report.too_large(&below(path, &plan.path(nth)), why);
            plan.leave_out(nth);
        }
    }
    plan.count();
    let total = plan
        .entries()
        .filter(|e| e.kind == Kind::File && how.good())
        .fold(0u64, |sum, e| sum.saturating_add(e.inode.bi_size));
    let advice = advice(
        damaged,
        "sizes may be wrong; export its directories one at a time, or if they look right",
    );
    within_limit(&shown(path), total, max_output, &advice)?;

    let open = Dirs::below(dir).map_err(|e| host(host_shown(dir), &e))?;
    let mut export = Export {
        img,
        target,
        at: path,
        dir,
        how,
        open,
        plan: &plan,
        names: RefCell::default(),
        doubted: doubted_above(img, path, report),
        folders: HashMap::new(),
        ours: HashMap::new(),
        made: Vec::new(),
        files: Good::default(),
        waiting: VecDeque::new(),
        may_wait: true,
        stopped: None,
        room: max_output,
    };
    let done = export.all(report);
    export.finish_folders(report);
    let (files, stopped) = (export.files, export.stopped.take());
    report.ended(files, how.rescue, stopped, |text| export.write_list(text));
    done
}

/// All that is below @path. What cannot be read of it is noted in @report, but
/// without @path itself there is nothing.
fn planned(img: &dyn Tree, path: &[Vec<u8>], report: &mut Report<'_>) -> Result<Plan> {
    let way = follow(img, path)?;
    let (top, top_u) = (way.inum, way.inode);
    if kind(&top_u).map_err(|e| of(path, e))? != Kind::Dir {
        return Err(other_kind(img, path, top, "not a directory"));
    }
    let mut plan = Plan::new((top, &top_u), img.memory());
    report.keep();
    if path.is_empty() {
        name_unreached(img, report);
    }
    let read = walk(img, path, (top, top_u), true, report, &mut |e| {
        plan.add(e).map(|()| Evidence::default())
    });
    read.map_err(|e| match e.class {
        Class::TooBig => of(path, Error::new(e.class, e.msg + "; nothing was written")),
        _ => e,
    })?;
    Ok(plan)
}

/// Why a file of @size bytes is left out, with @room left of the limit @max.
fn past_limit(size: u64, room: u64, max: u64) -> String {
    match size > max {
        true => format!("{size} bytes, more than the output limit of {max}"),
        false => format!("{size} bytes, more than the {room} left of the output limit of {max}"),
    }
}

/// The directory @path, as the first of an Export's @doubted, if the image
/// cannot be trusted on where it is or what it holds.
fn doubted_above(img: &dyn Tree, path: &[Vec<u8>], report: &mut Report<'_>) -> HashSet<usize> {
    let bad = |n: usize| {
        follow(img, &path[..n])
            .is_ok_and(|way| way.entries.verdict().is_some() || img.doubtful_names(way.inum))
    };
    if !(0..=path.len()).any(bad) {
        return HashSet::new();
    }
    report.unread_folder(&shown(path), DOUBTFUL_NAMES);
    HashSet::from([TOP])
}

const DOUBTFUL_NAMES: &str =
    "what the image says of the names in it is damaged: some may be missing";

const MAY_BE_WRONG: &str = "the mode and the time of this folder may be wrong";

/// @name with small letters: near enough to how a Mac compares names to choose one
/// that no entry of the image will want.
fn folded(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_lowercase()
}

/// Whether every other file would meet @e too, or, for a file that is there
/// already, @dir is not the place for this export.
fn ends_the_export(e: &io::Error) -> bool {
    use io::ErrorKind::{AlreadyExists, ReadOnlyFilesystem};
    is_full(e) || matches!(e.kind(), AlreadyExists | ReadOnlyFilesystem)
}

/// The file that Finder makes in a folder whose window is open: no sign that the
/// folder is the wrong one for this export. It can hold comments, so it is kept.
const FINDERS: &[u8] = b".DS_Store";

/// A name for a part of a file, and as it is told.
struct Place {
    spot: Spot,
    told: String,
}

/// A new file for what is written of a file of the image.
struct Part {
    place: Place,
    out: Box<dyn Out>,
    /// Its name tells what it is a part of, so it may stay when something is missing.
    tagged: bool,
}

/// Why an entry was not exported whole.
enum Failed<'a> {
    /// It is not known to be good: why, and whether what could be read is kept.
    Bad(Verdict, bool, String),
    /// The host does not take it.
    Host(io::Error),
    /// The host does not take its name, or has it already for another entry: why.
    Name(String),
    /// It is good, and good files are not wanted; whether the target has it from an
    /// export before.
    LeftOut(bool),
    /// Nothing yet: it is Export::waiting.
    Waits,
    /// There is no room for it in the output limit: why.
    TooLarge(String),
    /// It is whole, but under the name of a part, this one.
    Unnamed(io::Error, PathBuf),
    /// This directory above it could not be made.
    Folder(&'a Planned, Box<Failed<'a>>),
    /// A directory above it was left out, and that is said.
    Above,
}

type Done<'a, T> = std::result::Result<T, Failed<'a>>;

/// What became of a directory of the image.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Folder {
    There,
    /// Not there, and made only once something is saved in it.
    Absent,
    /// Left out, and all below it.
    Gone,
}

struct Export<'a> {
    img: &'a dyn Tree,
    target: &'a dyn Host,
    at: &'a [Vec<u8>],
    dir: &'a Path,
    how: How,
    open: Dirs,
    plan: &'a Plan,
    /// Every name that the image has in the directory last asked for, folded(),
    /// exported or not.
    names: RefCell<Option<(usize, Rc<HashSet<String>>)>>,
    /// The directories whose names cannot be trusted, and all below them; these and
    /// those that follow by their numbers in the plan.
    doubted: HashSet<usize>,
    /// The directories met so far.
    folders: HashMap<usize, Folder>,
    /// What this export made, and the directories it writes into.
    ours: HashMap<Id, usize>,
    /// The directories it made, each after the one it is in.
    made: Vec<usize>,
    files: Good,
    /// The files whose extents do not fit their inodes, while nothing else shows that the
    /// image is damaged: the reads of the others can.
    waiting: VecDeque<&'a Planned>,
    /// Not all of the others are read.
    may_wait: bool,
    /// The entry that ended the export.
    stopped: Option<String>,
    /// What may still be written, if only files that are not good are saved.
    room: u64,
}

impl<'a> Export<'a> {
    /// Every entry, links last; an error ends the export.
    fn all(&mut self, report: &mut Report<'_>) -> Result<()> {
        let done = self.in_turn(report);
        for e in std::mem::take(&mut self.waiting) {
            let why = "it waited for all other files, and the export stopped before";
            report.unwritten(&self.shown(e), why);
        }
        done
    }

    fn in_turn(&mut self, report: &mut Report<'_>) -> Result<()> {
        let plan = self.plan;
        let links = || plan.entries().filter(|e| e.kind == Kind::Symlink);
        for e in plan.entries().filter(|e| e.kind != Kind::Symlink) {
            self.entry(e, report)?;
        }
        if !self.waiting.is_empty() {
            // where the links are in the index has not been read yet
            for e in links() {
                self.img.evidence((e.inum, &e.inode));
            }
        }
        self.may_wait = false;
        while let Some(e) = self.waiting.pop_front() {
            self.entry(e, report)?;
        }
        links().try_for_each(|e| self.entry(e, report))
    }

    /// @e exported, skipped, or noted in @report; an error ends the export.
    fn entry(&mut self, e: &'a Planned, report: &mut Report<'_>) -> Result<()> {
        if e.kind == Kind::Dir {
            self.names_of(e, report);
        }
        let done = match e.kind {
            _ if self.folder(e.above) == Folder::Gone => {
                if e.kind == Kind::Dir {
                    self.folders.insert(e.nth, Folder::Gone);
                }
                Ok(())
            }
            Kind::Dir => self.directory(e),
            Kind::File => self.file(e, report).map(|found| {
                self.files.copied += 1;
                self.files.unchecked += u64::from(found.unchecked);
                self.note(e, found, report);
            }),
            Kind::Symlink => self.link(e, report),
            _ => {
                self.special(e, report);
                Ok(())
            }
        };
        let done = done.or_else(|why| self.failed(e, why, report));
        if done.is_err() {
            self.stopped = Some(self.shown(e));
        }
        done
    }

    /// What was @found of @e, which is copied, said if there is anything to say.
    fn note(&mut self, e: &Planned, found: Evidence, report: &mut Report<'_>) {
        if let Some(why) = found.noted {
            self.files.noted += 1;
            report.noted(&self.shown(e), why);
        }
    }

    /// Why @e was not exported, noted; an error if that ends the export.
    fn failed(&mut self, e: &Planned, why: Failed<'_>, report: &mut Report<'_>) -> Result<()> {
        let path = self.shown(e);
        match why {
            Failed::Above | Failed::Waits => {}
            Failed::Folder(dir, why) => return self.failed(dir, *why, report),
            Failed::LeftOut(there) => {
                self.files.left_out += 1;
                self.files.absent += u64::from(!there);
            }
            Failed::TooLarge(why) => report.too_large(&path, why),
            Failed::Bad(verdict, kept, why) => {
                if kept {
                    self.room = self.room.saturating_sub(e.inode.bi_size);
                }
                report.bad_file(&path, verdict, kept, why);
            }
            Failed::Name(why) => report.refused_name(&path, why + &self.with_all_in(e)),
            Failed::Unnamed(why, part) => report.unwritten(
                &path,
                format_args!(
                    "all of it is in {}, which could not be renamed: {why}",
                    host_shown(&part)
                ),
            ),
            Failed::Host(why) => {
                let mut said = host(host_shown(&self.path(&self.plan.path(e.nth))), &why);
                if ends_the_export(&why) {
                    if why.kind() == io::ErrorKind::AlreadyExists {
                        said.msg += "; nothing is overwritten, so export into an empty folder";
                    }
                    return Err(said);
                }
                if why.kind() == io::ErrorKind::PermissionDenied && !self.how.good() {
                    said.msg += "; allow writing to its folder, or export with --rescue --all \
                                 into an empty one";
                }
                report.unwritten(&path, said.msg + &self.with_all_in(e));
            }
        }
        Ok(())
    }

    /// The path of @e in the image, whole.
    fn shown(&self, e: &Planned) -> String {
        below(self.at, &self.plan.path(e.nth))
    }

    /// What goes with @e if that is left out.
    fn with_all_in(&self, e: &Planned) -> String {
        match e.inside {
            n if n != 0 && e.kind == Kind::Dir => {
                format!("; what is in it, {n} in all, is left out too")
            }
            _ => String::new(),
        }
    }

    /// Where @path is on the host, to be shown.
    fn path(&self, path: &[u8]) -> PathBuf {
        self.dir.join(OsStr::from_bytes(path))
    }

    /// Where @e is to be made: the directory it is in is there.
    fn spot(&mut self, e: &Planned) -> io::Result<Spot> {
        self.spot_in(&self.plan.path(e.above), &e.name)
    }

    /// Where @name is to be made in the directory at @above.
    fn spot_in(&mut self, above: &[u8], name: &[u8]) -> io::Result<Spot> {
        Ok(Spot {
            dir: self.open.open(self.target, above)?,
            name: name.to_vec(),
            path: self.path(&join(above, name)),
        })
    }

    /// What became of the directory with this number. One never met is none of the
    /// image's.
    fn folder(&self, nth: usize) -> Folder {
        match self.folders.get(&nth) {
            Some(folder) => *folder,
            None if nth == TOP => Folder::There,
            None => Folder::Gone,
        }
    }

    /// Why @spot could not be made, if the call for that gave @e.
    fn refused(&self, spot: &Spot, e: io::Error) -> Failed<'a> {
        if refuses_name(&e) {
            return Failed::Name(format!("the target does not take this name: {e}"));
        }
        if e.kind() == io::ErrorKind::AlreadyExists {
            let there = self.target.id(spot.dir.as_fd(), &spot.name).ok();
            if let Some(first) = there.and_then(|id| self.ours.get(&id)) {
                return self.same_name(*first);
            }
            if spot.name == FINDERS {
                return Failed::Name(format!(
                    "Finder has made its own file of this name in the target, which stays: {e}"
                ));
            }
        }
        Failed::Host(e)
    }

    fn same_name(&self, first: usize) -> Failed<'a> {
        let first = shorten(self.shown(self.plan.get(first)));
        Failed::Name(format!("in the target this is the same name as {first}"))
    }

    /// The directory @e made. If only what a file needs is made, it is looked for:
    /// an export before can have made it.
    fn directory(&mut self, e: &'a Planned) -> Done<'a, ()> {
        let folder = match self.how.good() {
            true => self.make(e).map(|()| Folder::There),
            false if self.folder(e.above) == Folder::Absent => Ok(Folder::Absent),
            false => self.look_for(e),
        };
        let now = *folder.as_ref().unwrap_or(&Folder::Gone);
        self.folders.insert(e.nth, now);
        folder.map(drop)
    }

    fn look_for(&mut self, e: &'a Planned) -> Done<'a, Folder> {
        let spot = self.spot(e).map_err(Failed::Host)?;
        match self.target.id(spot.dir.as_fd(), &spot.name) {
            Ok(id) => self.enter(e, id).map(|()| Folder::There),
            Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(Folder::Absent),
            Err(why) => Err(self.refused(&spot, why)),
        }
    }

    /// What to say of the good file or link @e where only the others are saved: an
    /// export before gave it, unless the target does not take its name, or has it
    /// already for another entry.
    fn good_one(&mut self, e: &'a Planned) -> Failed<'a> {
        if self.folder(e.above) != Folder::There {
            return Failed::LeftOut(false);
        }
        let Ok(spot) = self.spot(e) else {
            return Failed::LeftOut(false);
        };
        match self.target.id(spot.dir.as_fd(), &spot.name) {
            Ok(id) => match self.enter(e, id) {
                Ok(()) => Failed::LeftOut(true),
                Err(why) => why,
            },
            Err(why) if refuses_name(&why) => self.refused(&spot, why),
            Err(_) => Failed::LeftOut(false),
        }
    }

    /// The directory with this @id is @e's, unless it is another's.
    fn enter(&mut self, e: &'a Planned, id: Id) -> Done<'a, ()> {
        match self.ours.get(&id) {
            Some(first) => Err(self.same_name(*first)),
            None => {
                self.ours.insert(id, e.nth);
                Ok(())
            }
        }
    }

    fn make(&mut self, e: &'a Planned) -> Done<'a, ()> {
        let spot = self.spot(e).map_err(Failed::Host)?;
        let there = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
        let new = match self.target.make_dir(spot.dir.as_fd(), &spot.name) {
            Ok(()) => true,
            Err(why) if there(&why) && !self.how.good() => false,
            Err(why) => return Err(self.refused(&spot, why)),
        };
        if new {
            self.made.push(e.nth);
        }
        let id = self.target.id(spot.dir.as_fd(), &spot.name);
        let id = id.map_err(Failed::Host)?;
        if new {
            // whatever had this id before is gone: some file systems use one again
            self.ours.insert(id, e.nth);
            return Ok(());
        }
        self.enter(e, id)
    }

    /// The directory with this number made, and those above it, as far as they are not
    /// there.
    fn need(&mut self, mut nth: usize) -> Done<'a, ()> {
        let plan = self.plan;
        let mut absent = Vec::new();
        while self.folder(nth) == Folder::Absent {
            let e = plan.get(nth);
            absent.push(e);
            nth = e.above;
        }
        if self.folder(nth) == Folder::Gone {
            return Err(Failed::Above);
        }
        for e in absent.into_iter().rev() {
            let made = self.make(e);
            let now = match made {
                Ok(()) => Folder::There,
                Err(_) => Folder::Gone,
            };
            self.folders.insert(e.nth, now);
            made.map_err(|why| Failed::Folder(e, Box::new(why)))?;
        }
        Ok(())
    }

    /// The directories made get their modes and times, now that nothing more is
    /// made in them: the deepest first, as one can be closed to its owner too. One
    /// with something against its entry stays the user's alone: its inode may be
    /// that of another.
    fn finish_folders(&mut self, report: &mut Report<'_>) {
        for nth in std::mem::take(&mut self.made).into_iter().rev() {
            let e = self.plan.get(nth);
            if e.entry.verdict().is_some() {
                continue;
            }
            match self.open.open(self.target, &self.plan.path(nth)) {
                Ok(dir) => self.attributes(e, &*dir, report),
                Err(why) => self.no_attribute(e, "mode and time", &why, report),
            }
        }
    }

    /// What is neither a file, a directory nor a link.
    fn special(&mut self, e: &Planned, report: &mut Report<'_>) {
        // it can be a file, if its inode is damaged or another's; not if its
        // directory says the same of it
        let mut lost = self.lost();
        let sure = e.listed == Some(e.kind) && e.entry.verdict().is_none();
        let path = self.shown(e);
        if let Some(verdict) = self.suspect(e, &mut lost).filter(|_| !sure) {
            report.bad_file(&path, verdict, false, lost.skipped());
        } else if self.how.good() {
            report.unsupported(&path, "a special file");
        }
    }

    /// The link @e, to whatever it leads to. One that is not known to be good is
    /// like such a file; but what is known to be damaged leads nowhere, so it is
    /// never saved.
    fn link(&mut self, e: &'a Planned, report: &mut Report<'_>) -> Done<'a, ()> {
        let read = self.img.readlink(e.inum, &e.inode);
        let mut lost = self.lost();
        self.suspect(e, &mut lost);
        let to = match read {
            Ok(to) => to,
            Err(why) => {
                lost.why = Some(why);
                Vec::new()
            }
        };
        match lost.verdict() {
            None if !self.how.good() => return Err(self.good_one(e)),
            None => {}
            Some(Verdict::Unverified) if self.how.rescue => {
                return Err(self.save_link(e, &to, &lost, report));
            }
            Some(_) => return Err(bad(&lost, |why| why)),
        }
        let spot = self.spot(e).map_err(Failed::Host)?;
        match self.target.link(&to, spot.dir.as_fd(), &spot.name) {
            Err(why) if refuses_name(&why) => Err(Failed::Name(format!(
                "the target does not take this name, or not a link to a path of {} bytes: {why}",
                to.len()
            ))),
            Err(why) => Err(self.refused(&spot, why)),
            Ok(()) => {
                self.files.links += 1;
                self.link_made(e, &spot, report);
                self.note(e, lost.evidence, report);
                Ok(())
            }
        }
    }

    /// The link @e to @to saved under the name of one that cannot be verified, as
    /// @lost says; what to report.
    fn save_link(
        &mut self,
        e: &'a Planned,
        to: &[u8],
        lost: &Lost,
        report: &mut Report<'_>,
    ) -> Failed<'a> {
        let spot = match self.need(e.above) {
            Ok(()) => self.spot(e),
            Err(why) => return why,
        };
        let spot = match spot {
            Ok(spot) => spot,
            Err(why) => return Failed::Host(why),
        };
        let taken = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
        let mut saved = Err(io::ErrorKind::AlreadyExists.into());
        for place in self.places(e, &spot, Verdict::Unverified) {
            let made = self.target.link(to, spot.dir.as_fd(), &place.spot.name);
            saved = made.map(|()| place);
            if !saved.as_ref().is_err_and(taken) {
                break;
            }
        }
        match saved {
            Ok(place) => {
                self.link_made(e, &place.spot, report);
                let kept = lost.kept(e.inode.bi_size, &place.told);
                Failed::Bad(Verdict::Unverified, true, kept)
            }
            Err(why) if !taken(&why) && ends_the_export(&why) => Failed::Host(why),
            Err(why) => bad(lost, |lost| format!("{lost}; not saved: {why}")),
        }
    }

    fn link_made(&mut self, e: &'a Planned, spot: &Spot, report: &mut Report<'_>) {
        let dir = spot.dir.as_fd();
        if let Ok(id) = self.target.id(dir, &spot.name) {
            self.ours.insert(id, e.nth);
        }
        let time = self.img.time(e.inode.bi_mtime);
        if let Err(why) = set_link_time(dir, &spot.name, time) {
            self.no_attribute(e, "time", &why, report);
        }
    }

    /// Whether the names in directory @e can be trusted, for what is below it.
    fn names_of(&mut self, e: &Planned, report: &mut Report<'_>) {
        let path = self.shown(e);
        let above = self.doubted.contains(&e.above);
        let evidence = self.img.evidence((e.inum, &e.inode));
        // a file's inode can say that it is a directory: an empty one then
        let file = || evidence.of_the_inode() && self.img.readdir(e.inum, &e.inode).0.is_empty();
        let damaged = self.lost().damaged();
        let entry = e.entry.reasons(damaged).join("; ");
        if !above && !entry.is_empty() {
            report.unread_folder(&path, entry);
        } else if !above && (self.img.doubtful_names(e.inum) || file()) {
            report.unread_folder(&path, DOUBTFUL_NAMES);
        } else {
            // below a doubted directory its own entry has not been said yet
            let mut why = entry;
            if why.is_empty() && evidence.of_the_inodes() {
                why = evidence.reasons(damaged).join("; ");
            }
            if !why.is_empty() {
                report.unverified_folder(&path, format_args!("{why}; {MAY_BE_WRONG}"));
            }
            if !above {
                return;
            }
        }
        self.doubted.insert(e.nth);
    }

    /// For what there is against a file.
    fn lost(&self) -> Lost {
        Lost {
            disk_missing: self.img.disk_missing(),
            ..Lost::default()
        }
    }

    /// Whether something but its reads is against @e; what to @lost.
    fn suspect(&self, e: &Planned, lost: &mut Lost) -> Option<Verdict> {
        let file = self.img.evidence((e.inum, &e.inode));
        lost.evidence = file.and(e.entry.clone());
        if self.doubted.contains(&e.above) {
            lost.evidence.index.get_or_insert("names".into());
        }
        lost.verdict()
    }

    /// The file @e. It has a name that says it is a part until it is whole, and keeps
    /// that if bcm is killed, or if something is missing and what there is was asked
    /// for. Otherwise nothing is left of it. Gives what was found of a whole one.
    fn file(&mut self, e: &'a Planned, report: &mut Report<'_>) -> Done<'a, Evidence> {
        if self.may_wait && self.img.evidence((e.inum, &e.inode)).noted.is_some() {
            self.waiting.push_back(e);
            return Err(Failed::Waits);
        }
        if !self.how.good() {
            if !self.to_rescue(e) {
                return Err(self.good_one(e));
            }
            let size = e.inode.bi_size;
            if size > self.room {
                let why = past_limit(size, self.room, self.how.max_output);
                return Err(Failed::TooLarge(why));
            }
            self.need(e.above)?;
        }
        let to = self.spot(e).map_err(Failed::Host)?;
        let part = self.part_file(e, &to)?;
        self.in_pieces(e, &to, part, report)
    }

    /// @f, all of it written, is what is made of @e.
    fn file_made(&mut self, e: &'a Planned, f: &File, report: &mut Report<'_>) {
        if let Ok(id) = id_of(f) {
            self.ours.insert(id, e.nth);
        }
        self.attributes(e, f, report);
    }

    /// Whether @e is not known to be good. Read only if nothing else says so, and
    /// only where it has data: its size may be any.
    fn to_rescue(&self, e: &Planned) -> bool {
        let suspect = || self.suspect(e, &mut self.lost()).is_some();
        let (file, size) = ((e.inum, &e.inode), e.inode.bi_size);
        let unreadable = || {
            let mut from = 0;
            while let Some(data) = self.img.data_from(file, from).filter(|&at| at < size) {
                let start = data - data % self.img.piece();
                from = size.min(start.saturating_add(self.img.piece()));
                if self.img.read(file, start..from).is_err() {
                    return true;
                }
            }
            false
        };
        // again after the reads: they can meet more
        suspect() || unreadable() || suspect()
    }

    /// The file @e to @part, which gets the name @to if nothing is missing.
    fn in_pieces(
        &mut self,
        e: &'a Planned,
        to: &Spot,
        Part { place, out, tagged }: Part,
        report: &mut Report<'_>,
    ) -> Done<'a, Evidence> {
        let (size, at) = (e.inode.bi_size, &place.spot);
        let rescue = self.how.rescue && tagged;
        let unnamed = self.how.rescue && !tagged;
        let mut lost = self.lost();
        let worthless = |lost: &Lost| match rescue {
            true => lost.why.is_some() && lost.unread == size,
            false => lost.any(),
        };
        let not_kept = |why: String| match unnamed {
            true => {
                format!("{why}; what could be read was not kept, as no NAME.incomplete can be made")
            }
            false => why,
        };
        let f = written(out, |out| {
            self.copy(e, rescue, &mut lost, out)?;
            // finish() sets the length, which can fill a disk without sparse files
            match worthless(&lost) {
                true => Err(io::ErrorKind::InvalidData.into()),
                false => Ok(()),
            }
        });
        let done = f.and_then(|f| {
            self.file_made(e, &f, report);
            // a small file is not worth the wait for a disk
            self.target.close(f, size > self.img.piece())
        });
        match done {
            Ok(()) => {}
            Err(_) if worthless(&lost) => {
                return Err(bad(&lost, |why| gone(self.target, at, not_kept(why))));
            }
            Err(why) if is_full(&why) && (lost.any() || self.suspect(e, &mut lost).is_some()) => {
                let no_room = |lost: String| {
                    format!(
                        "{lost}; its size of {size} bytes may be wrong too, and has no room in \
                         the target ({why})"
                    )
                };
                return Err(bad(&lost, |why| gone(self.target, at, no_room(why))));
            }
            Err(why) => return Err(Failed::Host(removed(self.target, at, why))),
        }
        if let Some(verdict) = lost.verdict() {
            let told = self.unverified(e, to, place, verdict);
            return Err(Failed::Bad(verdict, true, lost.kept(size, &told)));
        }
        match self.target.rename(to.dir.as_fd(), &at.name, &to.name) {
            Ok(()) => Ok(lost.evidence),
            Err(why) if refuses_name(&why) || to.name == FINDERS => {
                Err(self.refused(to, removed(self.target, at, why)))
            }
            Err(why) => Err(Failed::Unnamed(why, place.spot.path)),
        }
    }

    /// @e to @out, up to the first place that cannot be read, or with @rescue
    /// all that can be; what is wrong with it to @lost.
    fn copy(
        &self,
        e: &Planned,
        rescue: bool,
        lost: &mut Lost,
        out: &mut dyn Out,
    ) -> io::Result<()> {
        let file = (e.inum, &e.inode);
        let mut stepped = Stepped::default();
        for range in pieces(e.inode.bi_size, self.img.piece()) {
            match self.img.read(file, range.clone()) {
                Ok(data) => out.write(&data)?,
                Err(why) if rescue => {
                    let (data, missing) = salvage(self.img, file, range, &mut stepped);
                    if missing != 0 {
                        lost.unread += missing;
                        lost.why.get_or_insert(why);
                    }
                    out.write(&data)?;
                }
                Err(why) => {
                    lost.why = Some(why);
                    return Ok(());
                }
            }
        }
        self.suspect(e, lost);
        Ok(())
    }

    /// The mode and the time of @e, which @made is. Without them it is whole all the
    /// same: it is said.
    fn attributes(&self, e: &Planned, made: impl AsFd, report: &mut Report<'_>) {
        if let Err(why) = set_mode(&made, mode(&e.inode)) {
            self.no_attribute(e, "mode", &why, report);
        }
        if let Err(why) = set_time(&made, self.img.time(e.inode.bi_mtime)) {
            self.no_attribute(e, "time", &why, report);
        }
    }

    fn no_attribute(&self, e: &Planned, what: &str, why: &io::Error, report: &mut Report<'_>) {
        report.unwritten(
            &self.shown(e),
            format_args!("exported, but its {what} could not be set: {why}"),
        );
    }

    /// The names beside @to for what is saved of @e, but for those that an entry
    /// of the image has.
    fn places(&self, e: &Planned, to: &Spot, verdict: Verdict) -> impl Iterator<Item = Place> {
        // what is not UTF-8 is given as list prints it: a Mac takes no other
        let name = match std::str::from_utf8(&to.name) {
            Ok(name) => name.to_owned(),
            Err(_) => escape(&to.name),
        };
        let names = self.names_in(e.above);
        (1..=MAX_FREE_NAMES).filter_map(move |n| {
            let this = saved_name(&name, verdict, n);
            let shown = host_shown(Path::new(&this));
            let told = match n {
                1 => shown,
                _ => {
                    let first = host_shown(Path::new(&saved_name(&name, verdict, 1)));
                    format!("{shown} ({first} is taken)")
                }
            };
            let spot = beside(&names, to, this)?;
            Some(Place { spot, told })
        })
    }

    /// The names beside @to for a part of @e where the target takes no longer ones.
    fn short_places(&self, e: &Planned, to: &Spot) -> impl Iterator<Item = Place> {
        let names = self.names_in(e.above);
        (1..=MAX_FREE_NAMES).filter_map(move |n| {
            let told = format!("bcm-{n}.tmp");
            let spot = beside(&names, to, told.clone())?;
            Some(Place { spot, told })
        })
    }

    /// The names that the image has in the directory with this number, folded().
    fn names_in(&self, nth: usize) -> Rc<HashSet<String>> {
        if let Some((of, names)) = &*self.names.borrow()
            && *of == nth
        {
            return names.clone();
        }
        let dir = self.plan.get(nth);
        // also of a directory that cannot be read to its end: what was found in it
        let (entries, _) = self.img.readdir(dir.inum, &dir.inode);
        let names: Rc<HashSet<_>> = Rc::new(entries.iter().map(|e| folded(&e.name)).collect());
        self.names.replace(Some((nth, names.clone())));
        names
    }

    /// The name of the file @e, all of it written to @part, once it has the one for
    /// @verdict. If that cannot be given it keeps the one it has.
    fn unverified(&self, e: &Planned, to: &Spot, part: Place, verdict: Verdict) -> String {
        if verdict == Verdict::Damaged {
            return part.told;
        }
        for place in self.places(e, to, verdict) {
            let dir = to.dir.as_fd();
            match self.target.rename(dir, &part.spot.name, &place.spot.name) {
                Ok(()) => return place.told,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => break,
            }
        }
        part.told
    }

    /// A new file for the parts of @e beside @to, under a name no entry of the
    /// image has. An error if @to is taken, before all of @e is read for nothing.
    fn part_file(&self, e: &Planned, to: &Spot) -> Done<'a, Part> {
        // the good file of an export before does no harm: @to is not made
        if self.how.good() {
            free(self.target, to).map_err(|e| self.refused(to, e))?;
        }
        let part = |(place, out), tagged| Part { place, out, tagged };
        match self.first_free(self.places(e, to, Verdict::Damaged)) {
            Ok(made) => Ok(part(made, true)),
            Err(e) if !refuses_name(&e) && e.kind() != io::ErrorKind::AlreadyExists => {
                Err(Failed::Host(e))
            }
            Err(_) => {
                let made = self.first_free(self.short_places(e, to));
                made.map(|made| part(made, false)).map_err(Failed::Host)
            }
        }
    }

    /// A new file at the first of @places that is free.
    fn first_free(&self, places: impl Iterator<Item = Place>) -> io::Result<(Place, Box<dyn Out>)> {
        for place in places {
            let made = self.target.create(place.spot.dir.as_fd(), &place.spot.name);
            match made {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                made => return made.map(|out| (place, out)),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// @text in a new file in the target, under a name that the image does not have
    /// there, also for what is not exported; a file that is there is left alone. The
    /// name.
    fn write_list(&mut self, text: &str) -> Result<String> {
        let names = self.names_in(TOP);
        for n in 1..=MAX_FREE_NAMES {
            let name = match n {
                1 => "bcm-skipped.txt".into(),
                n => format!("bcm-skipped-{n}.txt"),
            };
            if names.contains(&name) {
                continue;
            }
            let path = self.path(name.as_bytes());
            let said = |e| host(host_shown(&path), &e);
            let spot = self.spot_in(b"", name.as_bytes()).map_err(said)?;
            let out = match self.target.create(spot.dir.as_fd(), &spot.name) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                out => out.map_err(said)?,
            };
            let list = written(out, |out| out.write(text.as_bytes()));
            return match list.and_then(|f| self.target.close(f, true)) {
                Ok(()) => Ok(name),
                Err(e) => Err(said(removed(self.target, &spot, e))),
            };
        }
        Err(Error::new(
            Class::HostIo,
            format!(
                "{}: bcm-skipped.txt and {} names like it are taken",
                host_shown(self.dir),
                MAX_FREE_NAMES - 1
            ),
        ))
    }
}

/// The name @name beside @to, if it is none of @names, those that the image has there.
fn beside(names: &HashSet<String>, to: &Spot, name: String) -> Option<Spot> {
    (!names.contains(&folded(name.as_bytes()))).then(|| Spot {
        dir: to.dir.clone(),
        path: to.path.with_file_name(&name),
        name: name.into_bytes(),
    })
}

/// Nothing of a file is exported; @say adds to why.
fn bad<'a>(lost: &Lost, say: impl FnOnce(String) -> String) -> Failed<'a> {
    // only what has a verdict comes here
    let verdict = lost.verdict().unwrap_or(Verdict::Damaged);
    Failed::Bad(verdict, false, say(lost.skipped()))
}

/// How many names are tried for a part of a file, and for the list of what was
/// not copied.
const MAX_FREE_NAMES: u32 = 100;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ended;
    use crate::host::System;
    use crate::test_tree::{AppleLike, Making, PIECE, Scratch, TestTree, disk_with};
    use rustix::io::Errno;
    use std::os::fd::BorrowedFd;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::time::{Duration, UNIX_EPOCH};

    const WHOLE: How = How {
        max_output: u64::MAX,
        rescue: false,
        all: false,
    };
    const RESCUE: How = How {
        rescue: true,
        all: true,
        ..WHOLE
    };

    /// An export of @img to @to: the exit code, and what it said.
    fn exported_by(host: &dyn Host, img: &TestTree, to: &Scratch) -> (i32, String) {
        ended(|report| export(img, host, &[], &to.0, WHOLE, report))
    }

    fn rescued(img: &TestTree, to: &Scratch) -> (i32, String) {
        ended(|report| export(img, &System, &[], &to.0, RESCUE, report))
    }

    fn exported(img: &TestTree, to: &Scratch) -> (i32, String) {
        exported_by(&System, img, to)
    }

    /// @said a line each, without the `bcm: ` that all but the last words have.
    fn lines(said: &str) -> Vec<&str> {
        said.lines()
            .map(|l| l.strip_prefix("bcm: ").unwrap_or(l))
            .collect()
    }

    const AGAIN: &str =
        "To save what can be read of the skipped files, run it again with --rescue.";

    /// The list in @to.
    fn list(to: &Scratch) -> Vec<String> {
        let text = String::from_utf8(to.read("bcm-skipped.txt")).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn r2_r3_a_damaged_file_is_skipped_and_named() {
        let to = Scratch::new("unreadable");
        let img = TestTree::new()
            .dir("d")
            .file("d/a", b"one")
            .file_cut("d/b", b"two", 0)
            .file("d/c", b"three")
            .file("z", b"four");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "d/a", "d/c", "z"]);
        assert_eq!(to.read("d/c"), b"three");
        assert_eq!(
            list(&to),
            ["not read: /d/b: damaged: reading file data: EIO"]
        );
        let lines = lines(&said);
        assert_eq!(
            lines,
            [
                "not read: /d/b: damaged: reading file data: EIO",
                "Export finished with errors.",
                "  3 files copied",
                "  1 damaged file skipped",
                "  (list: bcm-skipped.txt)",
                "To save what can be read of the skipped file, run it again with --rescue.",
            ]
        );
    }

    #[test]
    fn a_directory_or_an_inode_that_cannot_be_read_does_not_end_the_export() {
        let to = Scratch::new("dir");
        let img = TestTree::new()
            .no_inode("a")
            .dir("bad")
            .file("bad/early", b"1")
            .cut_dir("bad")
            .dir("good")
            .file("good/f", b"2")
            .loop_to("good/up", "good");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            [
                "bad/",
                "bad/early",
                "bcm-skipped.txt",
                "good/",
                "good/f",
                "good/up/"
            ]
        );
        assert!(
            said.starts_with("bcm: not read: /a: unreadable: inode 1:"),
            "{said}"
        );
        assert!(said.contains("\nbcm: not read: /bad: unreadable: reading a directory: EIO\n"));
        assert!(said.contains(
            "\n  1 damaged file skipped\n  \
             2 folders that may hold more files than were found\n  (list: bcm-skipped.txt)\n"
        ));
    }

    #[test]
    fn what_a_wrong_entry_leads_to_is_exported_only_by_the_right_one() {
        let to = Scratch::new("wrong-entry");
        let img = TestTree::new()
            .dir("z")
            .file("z/f", b"1")
            .loop_to("a", "z")
            .wrong_entry("a")
            .file("g", b"2")
            .loop_to("h", "g")
            .wrong_entry("h");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a/", "bcm-skipped.txt", "g", "z/", "z/f"]);
        let list = list(&to);
        assert_eq!(list.len(), 2, "{list:?}");
        assert!(list[0].starts_with("not read: /a: its inode names another place"));
        assert!(list[1].starts_with("not read: /h: damaged: its inode names another place"));
    }

    #[test]
    fn what_is_below_a_wrong_entry_is_not_verified_also_from_there() {
        let img = TestTree::new()
            .dir("d")
            .file("d/f.x", b"1")
            .wrong_entry("d");
        let to = Scratch::new("below-wrong");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/"]);

        let to = Scratch::new("below-wrong-rescue");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "d/f.unverified.x"]);

        let to = Scratch::new("from-wrong");
        let (code, said) =
            ended(|report| export(&img, &System, &[b"d".to_vec()], &to.0, WHOLE, report));
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt"]);
    }

    #[test]
    fn a_file_whose_change_was_cut_off_is_not_exported_as_good() {
        let img = TestTree::new()
            .file("f", b"1")
            .file("g", b"2")
            .cut_off_file("f");
        let to = Scratch::new("cut-off");
        assert_eq!(exported(&img, &to).0, 6);
        assert_eq!(to.holds(), ["bcm-skipped.txt", "g"]);

        let to = Scratch::new("cut-off-rescue");
        assert_eq!(rescued(&img, &to).0, 6);
        assert_eq!(to.holds(), ["bcm-skipped.txt", "f.incomplete", "g"]);
    }

    #[test]
    fn a_file_that_was_being_cut_is_exported_as_the_shorter_one() {
        let large = data(3 * PIECE);
        for size in [0, 5, PIECE, PIECE + 1] {
            let img = TestTree::new()
                .file("f", &large)
                .being_cut("f", size as u64);
            let to = Scratch::new("being-cut");
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 0, "{said}");
            assert_eq!(to.holds(), ["f"]);
            assert!(to.read("f") == large[..size], "{size}");
        }
    }

    /// @len bytes, none of them zero.
    fn data(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 + 1).collect()
    }

    #[test]
    fn r2_nothing_of_a_damaged_file_is_copied_unless_asked_for() {
        let img = TestTree::new()
            .file_cut("large", &data(3 * PIECE), 2 * PIECE)
            .file_bad("small", &data(PIECE), 512, &[7])
            .file("z", b"good");
        let to = Scratch::new("damaged");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "z"]);
        assert_eq!(
            lines(&said),
            [
                "not read: /large: damaged: reading file data: EIO",
                "not read: /small: damaged: reading file data: EIO",
                "Export finished with errors.",
                "  1 file copied",
                "  2 damaged files skipped",
                "  (list: bcm-skipped.txt)",
                AGAIN,
            ]
        );
    }

    #[test]
    fn r4_r6_a_rescued_file_has_all_that_can_be_read_at_its_place() {
        const EXTENT: usize = 512;
        for (name, len, bad) in [
            ("small-first", PIECE - 9, &[0][..]),
            ("small-middle", PIECE - 9, &[3, 4]),
            ("small-last", PIECE - 9, &[7]),
            ("large-first", 3 * PIECE + 9, &[0]),
            ("large-middle", 3 * PIECE + 9, &[8, 12]),
            ("large-last", 3 * PIECE + 9, &[24]),
            ("large-all-over", 3 * PIECE + 9, &[1, 9, 10, 23]),
        ] {
            let whole = data(len);
            let mut want = whole.clone();
            for b in bad {
                want[b * EXTENT..len.min((b + 1) * EXTENT)].fill(0);
            }
            let missing = want.iter().filter(|&&b| b == 0).count();
            let to = Scratch::new(name);
            let img = TestTree::new()
                .file_bad("f", &whole, EXTENT, bad)
                .file("g", b"good")
                .file("h", &whole);
            let (code, said) = rescued(&img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcm-skipped.txt", "f.incomplete", "g", "h"]);
            assert!(to.read("f.incomplete") == want, "{name}");
            assert!(to.read("h") == whole, "{name}");
            let part = to.0.join("f.incomplete");
            let line = format!(
                "not read: /f: damaged: reading file data: EIO; {missing} of its {len} bytes are \
                 missing, the rest is in f.incomplete, with zeroes in their place"
            );
            assert_eq!(list(&to), [&*line]);
            assert_eq!(
                lines(&said),
                [
                    &*line,
                    "Export finished with errors.",
                    "  2 files copied",
                    "  1 damaged file saved as NAME.incomplete, as far as it can be read",
                    "  (list: bcm-skipped.txt)",
                ]
            );
            let time = std::fs::metadata(part).unwrap().modified().unwrap();
            assert_eq!(time, UNIX_EPOCH + Duration::from_secs(1));
        }
    }

    #[test]
    fn r4_a_rescue_tells_the_files_of_which_nothing_is_left() {
        let to = Scratch::new("nothing");
        let img = TestTree::new()
            .file_cut("a", &data(3 * PIECE), 0)
            .file_cut("b", b"small", 0)
            .file_bad("c", &data(PIECE), 1024, &[2]);
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "c.incomplete"]);
        assert!(said.contains("/a: damaged: reading file data: EIO\n"));
        assert!(said.ends_with(
            "\n  1 damaged file saved as NAME.incomplete, as far as it can be read\n  \
             2 damaged files skipped\n  (list: bcm-skipped.txt)\n"
        ));
    }

    #[test]
    fn r2_r4_a_file_whose_extents_are_wrong_is_damaged_though_all_of_it_was_read() {
        for (len, bad, gone, up_to) in [
            (PIECE, &[][..], 1024, 1024),
            (100, &[], 1 << 20, 100),
            (3 * PIECE, &[], 1024, 1024),
            (3 * PIECE, &[], 0, 0),
            (3 * PIECE, &[2, 3], 1024, 2048),
            (3 * PIECE, &[], 9 * PIECE as u64, 3 * PIECE),
        ] {
            let whole = data(len);
            let img = TestTree::new()
                .damaged()
                .file_bad("f", &whole, 512, bad)
                .doubtful("f", gone)
                .file("g", &whole);
            let to = Scratch::new("doubt");
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcm-skipped.txt", "g"]);
            assert!(said.contains("  1 damaged file skipped"), "{said}");

            let to = Scratch::new("doubt-rescue");
            let (code, said) = rescued(&img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcm-skipped.txt", "f.incomplete", "g"]);
            let mut want = whole.clone();
            bad.iter().for_each(|b| want[b * 512..][..512].fill(0));
            assert!(to.read("f.incomplete") == want);
            let missing =
                format!("up to {up_to} of its {len} bytes are missing, nobody can say where; ");
            let missing = if up_to == 0 { "" } else { &missing };
            let line = format!(
                "its extents are wrong; {missing}what was read is in f.incomplete, and some of it \
                 may be wrong or at a wrong place\n"
            );
            assert!(said.contains(&line), "{said}");
        }
    }

    #[test]
    fn a_tree_that_takes_too_much_memory_writes_nothing() {
        let tree = || {
            let mut img = TestTree::new();
            for n in 0..50 {
                img = img.file(&format!("f{n:02}"), b"1");
            }
            img
        };
        let to = Scratch::new("memory");
        let (code, said) = exported(&tree().memory(10_000), &to);
        assert_eq!(code, 8, "{said}");
        assert!(said.starts_with("bcm: /: more files and folders than bcm holds in memory"));
        assert!(
            said.contains("one at a time; nothing was written"),
            "{said}"
        );
        assert!(!to.0.exists());

        let (code, said) = exported(&tree().memory(1 << 20), &to);
        assert_eq!((code, to.holds().len()), (0, 50), "{said}");
    }

    #[test]
    fn a_wrong_count_alone_is_a_note_that_names_the_file() {
        let img = TestTree::new()
            .file("a", b"1")
            .doubtful("a", 512)
            .symlink("l", b"a")
            .doubtful("l", 0)
            .file("z", b"2");
        let to = Scratch::new("noted");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(to.holds(), ["a", "l -> a", "z"]);
        let lines = lines(&said);
        assert!(lines[0].starts_with("note: /a: its extents are wrong; "));
        assert!(lines[1].starts_with("note: /l: its extents are wrong; "));
        assert_eq!(
            lines[2..],
            [
                "Export finished. 2 files copied.",
                "  1 link copied",
                "  2 copied files have a note, see above",
            ]
        );
        // one that is good is none to rescue
        let only = How {
            all: false,
            ..RESCUE
        };
        let to = Scratch::new("noted-rescue");
        let (code, said) = ended(|report| export(&img, &System, &[], &to.0, only, report));
        assert_eq!((code, to.holds().len()), (0, 0), "{said}");
    }

    /// A new file whose length cannot be set, if it is a part of any but `z`.
    fn no_room_at_the_end(at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Box<dyn Out>> {
        struct Full(Box<dyn Out>);
        impl Out for Full {
            fn write(&mut self, data: &[u8]) -> io::Result<()> {
                self.0.write(data)
            }

            fn finish(self: Box<Self>) -> io::Result<File> {
                Err(io::ErrorKind::StorageFull.into())
            }
        }
        let out = System.create(at, name)?;
        match name.ends_with(b".incomplete") && name != b"z.incomplete" {
            true => Ok(Box::new(Full(out))),
            false => Ok(out),
        }
    }

    #[test]
    fn a_damaged_file_with_a_size_the_disk_has_no_room_for_does_not_end_the_export() {
        let img = TestTree::new()
            .damaged()
            .file_cut("a", &data(3 * PIECE), 0)
            .file_cut("b", &data(3 * PIECE), PIECE)
            .file("c", &data(3 * PIECE))
            .doubtful("c", 0)
            .file("z", b"1");
        let to = Scratch::new("no-room");
        let (code, said) = ended(|report| {
            export(
                &img,
                &Making(no_room_at_the_end),
                &[],
                &to.0,
                RESCUE,
                report,
            )
        });
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "z"]);
        let lines = lines(&said);
        assert_eq!(lines[0], "not read: /a: damaged: reading file data: EIO");
        for (line, name) in lines[1..3].iter().zip(["b", "c"]) {
            assert!(line.starts_with(&format!("not read: /{name}: damaged: ")));
            assert!(line.contains("; its size of 12288 bytes may be wrong too, and has no room"));
        }
        assert_eq!(lines[5], "  3 damaged files skipped");
    }

    #[test]
    fn a_rescue_of_an_intact_image_is_an_export() {
        let to = Scratch::new("rescue-intact");
        let img = TestTree::new()
            .file("a", &data(2 * PIECE))
            .file("b", b"small")
            .file("empty", b"");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(to.holds(), ["a", "b", "empty"]);
        assert_eq!(said, "bcm: Export finished. 3 files copied.\n");
    }

    #[test]
    fn r1_r2_nothing_below_a_directory_with_doubtful_names_is_trusted() {
        let img = TestTree::new()
            .file("a", b"1")
            .dir("d")
            .doubtful_dir("d")
            .file("d/b", b"2")
            .dir("d/e")
            .file("d/e/c", &data(3 * PIECE))
            .dir("f")
            .file("f/g", b"4");
        let to = Scratch::new("names");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6);
        assert_eq!(
            to.holds(),
            ["a", "bcm-skipped.txt", "d/", "d/e/", "f/", "f/g"]
        );
        assert_eq!(said.matches("bcm: not read: ").count(), 1, "{said}");
        for file in ["/d/b", "/d/e/c"] {
            let line = format!(
                "bcm: not verified: {file}: the index that leads to it is damaged (names)\n"
            );
            assert!(said.contains(&line), "{said}");
        }
        assert!(said.contains(
            "\n  2 files copied\n  2 files skipped that cannot be verified: they are \
             probably fine, but the index that leads to them is damaged\n  \
             1 folder that may hold more files than were found\n  (list: bcm-skipped.txt)\n"
        ));
        let to = Scratch::new("names-rescue");
        rescued(&img, &to);
        assert_eq!(to.read("d/b.unverified"), b"2");
        assert!(to.read("d/e/c.unverified") == data(3 * PIECE));

        for (img, at) in [
            (&img, "d/e"),
            (
                &TestTree::new().dir("d").file("d/b", b"2").doubtful_dir(""),
                "d",
            ),
        ] {
            let path: Vec<_> = at.split('/').map(|c| c.as_bytes().to_vec()).collect();
            let to = Scratch::new("names-above");
            let (code, said) = ended(|report| export(img, &System, &path, &to.0, WHOLE, report));
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcm-skipped.txt"]);
        }
    }

    #[test]
    fn r1_a_file_that_its_damaged_inode_makes_something_else_is_named() {
        let to = Scratch::new("kind");
        let img = TestTree::new()
            .damaged()
            .bad_symlink("a")
            .doubtful("a", 0)
            .listed_as("a", Kind::File)
            .bad_symlink("b")
            .dir("d")
            .doubtful("d", 0)
            .dir("e")
            .doubtful("e", 0)
            .file("e/f", b"1")
            .file("g", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        let lines = lines(&said);
        assert!(lines[1].starts_with(
            "not read: /a: damaged: reading file data: EIO; its extents are wrong; its directory "
        ));
        assert_eq!(lines[2], "not read: /b: damaged: reading file data: EIO");
        assert_eq!(lines[0], format!("not read: /d: {DOUBTFUL_NAMES}"));
        assert_eq!(lines[3], "Export finished with errors.");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "e/", "e/f", "g"]);
    }

    #[test]
    fn a_file_with_a_wrong_count_is_judged_by_what_all_the_others_show() {
        let img = || {
            TestTree::new()
                .file("a", b"0")
                .doubtful("a", 1)
                .symlink("l", b"z")
                .file("z", b"1")
        };
        let to = Scratch::new("count-alone");
        let (code, said) = exported(&img(), &to);
        assert_eq!(code, 0, "{said}");
        assert!(said.contains("bcm: note: /a: its extents are wrong"));
        assert_eq!(to.holds(), ["a", "l -> z", "z"]);

        const ONLY_RESCUE: How = How {
            all: false,
            ..RESCUE
        };
        for shows in ["z", "l"] {
            for (how, holds) in [
                (WHOLE, &["bcm-skipped.txt", "l -> z", "z"][..]),
                (RESCUE, &["a.incomplete", "bcm-skipped.txt", "l -> z", "z"]),
                (ONLY_RESCUE, &["a.incomplete", "bcm-skipped.txt"]),
            ] {
                let (img, to) = (img().damage_at(shows), Scratch::new("count-first"));
                let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
                assert_eq!(code, 6, "{said}");
                assert!(!said.contains("note:"), "{said}");
                assert_eq!(to.holds(), holds, "{shows}");
            }
        }

        let to = Scratch::new("count-stopped");
        let full = disk_with(0, io::ErrorKind::StorageFull);
        let (code, said) = exported_by(&full, &img(), &to);
        assert_eq!(code, 3, "{said}");
        assert!(said.contains("bcm: not written: /a: it waited for all other files"));
        assert!(said.contains("Export stopped at /z: "), "{said}");
    }

    #[test]
    fn a_subvolume_that_no_folder_leads_to_is_in_the_list() {
        let ids: Vec<_> = (2..32).collect();
        let img = TestTree::new().file("a", b"1").unreached(&ids);
        let to = Scratch::new("unreached");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a", "bcm-skipped.txt"]);
        let list = list(&to);
        assert!(list[0].starts_with("not read: /: no folder leads to these subvolumes, "));
        assert!(list[0].ends_with(
            ": 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, \
             19, 20, 21 and 10 more"
        ));
        assert!(said.contains("\n  1 folder that may hold more files than were found\n"));
    }

    #[test]
    fn a_special_file_is_none_of_the_files_that_cannot_be_verified() {
        let img = || TestTree::new().file("a", b"1").pipe("p");
        for (img, code) in [
            (img(), 0),
            (img().unverified("p"), 0),
            (img().doubtful("p", 0), 0),
            (img().doubtful_dir(""), 6),
        ] {
            let to = Scratch::new("special");
            let (got, said) = exported(&img, &to);
            assert_eq!(got, code, "{said}");
            assert!(said.contains("bcm: not supported: /p: a special file\n"));
            assert!(
                said.contains("\n  1 special file (a pipe, socket or device) left out"),
                "{said}"
            );
            assert!(!said.contains(" /p: the index"), "{said}");
            assert!(!to.holds().contains(&"p".to_owned()));
        }
        // its directory calls it a file: that is what may be lost
        let img = img().unverified("p").listed_as("p", Kind::File);
        let (code, said) = exported(&img, &Scratch::new("no-special"));
        assert_eq!(code, 6, "{said}");
        assert!(said.contains("\n  1 damaged file skipped\n"), "{said}");
    }

    #[test]
    fn what_its_directory_calls_something_else_is_not_exported_as_good() {
        let img = TestTree::new()
            .dir("d")
            .listed_as("d", Kind::File)
            .file("d/f", b"1")
            .file("f", b"to")
            .listed_as("f", Kind::Symlink)
            .file("good", b"1")
            .symlink("l", b"to")
            .listed_as("l", Kind::File);
        let to = Scratch::new("other-kind");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "good"]);
        for name in ["d", "f", "l"] {
            let line = format!("not read: /{name}: ");
            let named = |l: &String| l.starts_with(&line) && l.contains("disagree on what it is");
            assert!(list(&to).iter().any(named), "{said}");
        }
    }

    #[test]
    fn a_folder_whose_inode_cannot_be_verified_is_made_and_named() {
        let to = Scratch::new("folder-inode");
        let img = TestTree::new()
            .dir("d")
            .perm("d", 0o750)
            .unverified("d")
            .file("d/f", b"1")
            .dir("e")
            .file("e/f", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "d/f", "e/", "e/f"]);
        assert_eq!(attributes(&to, "d"), (0o750, 1));
        assert_eq!(
            list(&to),
            [format!(
                "not verified: /d: the index that leads to it is damaged (inodes); {MAY_BE_WRONG}"
            )]
        );
        assert!(
            said.contains(
                "\n  2 files copied\n  \
             1 folder whose mode and time cannot be verified\n  (list: bcm-skipped.txt)\n"
            ),
            "{said}"
        );
        assert!(!said.contains("--rescue"), "{said}");
    }

    #[test]
    fn with_the_whole_index_in_doubt_each_folder_is_named_too() {
        let to = Scratch::new("folder-journal");
        let img = TestTree::new()
            .damaged()
            .doubtful_dir("")
            .dir("d")
            .unverified_by("d", crate::doubt::ALL)
            // the btrees can be of different ages then, and so contradict each other
            .dir("e")
            .unverified_by("e", crate::doubt::ALL)
            .wrong_entry("e")
            .dir("e/f")
            .wrong_entry("e/f");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        let line = format!("; {MAY_BE_WRONG}");
        for path in ["d", "e", "e/f"] {
            let start = format!("not verified: /{path}: ");
            let named = |l: &&String| l.starts_with(&start) && l.ends_with(&line);
            assert_eq!(list(&to).iter().filter(named).count(), 1, "{path}: {said}");
        }
    }

    #[test]
    fn a_copied_file_without_checksums_is_counted_whatever_its_size() {
        let large = data(3 * PIECE);
        let img = TestTree::new()
            .file("a", b"1")
            .unchecked("a")
            .file("b", &large)
            .unchecked("b")
            .file("c", b"3");
        let to = Scratch::new("unchecked-one-read");
        let (_, said) = exported_by(&Making(no_part), &img, &to);
        assert!(said.contains("\n  2 files have no checksums, "), "{said}");
        let to = Scratch::new("unchecked");
        let (code, said) = exported(&img, &to);
        assert_eq!(
            (code, &*said),
            (
                0,
                "bcm: Export finished. 3 files copied.\n  \
                 2 files have no checksums, so damage in them cannot be noticed.\n"
            )
        );
        assert!(to.read("b") == large);
        // what is not copied is not one of them
        let img = img.unverified("a").file_cut("e", b"5", 0).unchecked("e");
        let (_, said) = exported(&img, &Scratch::new("unchecked-bad"));
        assert!(said.contains("\n  1 file has no checksum, "), "{said}");
    }

    #[test]
    fn what_may_be_on_a_missing_disk_is_not_said_to_be_damaged() {
        let img = TestTree::new()
            .file_cut("a", b"one", 0)
            .file_cut("b", &data(3 * PIECE), PIECE)
            .file("c", b"3")
            .unverified("c")
            .without_a_disk();
        for how in [WHOLE, RESCUE] {
            let to = Scratch::new("no-disk");
            ended(|report| export(&img, &System, &[], &to.0, how, report));
            let list = list(&to);
            assert_eq!(list.len(), 3);
            for line in list {
                let may = line.matches("damaged, or on the missing disk").count();
                assert_eq!(may, line.matches("damaged").count(), "{line}");
                assert_eq!(may, 1, "{line}");
            }
        }
    }

    #[test]
    fn r7_a_file_that_cannot_be_verified_takes_no_name() {
        let to = Scratch::new("unverified-names");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("a.unverified.x"), b"mine").unwrap();
        let img = TestTree::new()
            .file("a.x", b"1")
            .unverified("a.x")
            .file("b.x", &data(3 * PIECE))
            .unverified("b.x")
            .file("B.Unverified.X", b"the image's own");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            [
                "B.Unverified.X",
                "a.unverified-2.x",
                "a.unverified.x",
                "b.unverified-2.x",
                "bcm-skipped.txt"
            ]
        );
        assert_eq!(to.read("a.unverified.x"), b"mine");
        assert_eq!(to.read("a.unverified-2.x"), b"1");
        assert!(said.contains(
            "what was read is in a.unverified-2.x (a.unverified.x is taken), and it is probably"
        ));
    }

    #[test]
    fn a_file_that_cannot_be_verified_is_told_from_a_damaged_one() {
        let img = TestTree::new()
            .file("a", b"1")
            .unverified("a")
            .file_cut("b", &data(3 * PIECE), PIECE)
            .unverified("b")
            .file("c", &data(3 * PIECE))
            .unverified("c");
        let to = Scratch::new("unverified");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt"]);
        const INDEX: &str = "the index that leads to it is damaged (inodes)";
        assert_eq!(
            list(&to),
            [
                "not read: /b: damaged: reading file data: EIO".into(),
                format!("not verified: /a: {INDEX}"),
                format!("not verified: /c: {INDEX}"),
            ]
        );
        assert!(said.contains(
            "\n  1 damaged file skipped\n  2 files skipped that cannot be verified: they are "
        ));

        let to = Scratch::new("unverified-rescue");
        let (_, said) = rescued(&img, &to);
        assert_eq!(
            to.holds(),
            [
                "a.unverified",
                "b.incomplete",
                "bcm-skipped.txt",
                "c.unverified"
            ]
        );
        assert!(to.read("c.unverified") == data(3 * PIECE));
        assert!(said.contains(&format!(
            "bcm: not verified: /c: {INDEX}; what was read is in c.unverified, and it is probably \
             fine\n"
        )));
        assert!(said.contains(&format!(
            "EIO; {INDEX}; up to {} of its {} bytes are missing, nobody can say where; ",
            2 * PIECE,
            3 * PIECE
        )));
    }

    #[test]
    fn r7_a_rescue_leaves_the_file_there_that_has_the_name_of_a_bad_one() {
        let to = Scratch::new("only-there");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("f"), b"mine").unwrap();
        let img = TestTree::new().file_bad("f", &data(3 * PIECE), 512, &[3]);
        let how = How {
            all: false,
            ..RESCUE
        };
        let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "f", "f.incomplete"]);
        assert_eq!(to.read("f"), b"mine");
    }

    #[test]
    fn r4_r7_a_rescue_goes_into_the_folder_of_the_export_before() {
        const ONLY: How = How {
            all: false,
            ..RESCUE
        };
        let large = data(3 * PIECE);
        let img = TestTree::new()
            .file("a", b"1")
            .file_cut("b", b"two", 0)
            .symlink("l", b"a")
            .dir("d")
            .file("d/good", &large)
            .file_bad("d/bad", &large, 512, &[3])
            .file_cut("d/none", &large, 0)
            .file("d/maybe.x", b"2")
            .unverified("d/maybe.x")
            .dir("e")
            .file("e/good", b"1");
        for before in [0, 1, 2] {
            let to = Scratch::new("only");
            if before > 0 {
                exported(&img, &to);
            }
            let rescue = || ended(|report| export(&img, &System, &[], &to.0, ONLY, report));
            if before == 2 {
                rescue();
            }
            let held = to.holds();
            let (code, said) = rescue();
            assert_eq!(code, 6, "{said}");
            let mut new = to.holds();
            new.retain(|p| !held.contains(p));
            let want: &[&str] = match before {
                0 => &[
                    "bcm-skipped.txt",
                    "d/",
                    "d/bad.incomplete",
                    "d/maybe.unverified.x",
                ],
                1 => &[
                    "bcm-skipped-2.txt",
                    "d/bad.incomplete",
                    "d/maybe.unverified.x",
                ],
                _ => &[
                    "bcm-skipped-3.txt",
                    "d/bad.incomplete-2",
                    "d/maybe.unverified-2.x",
                ],
            };
            assert_eq!(new, want);
            assert_eq!(
                said.contains("is in d/bad.incomplete-2 (")
                    || said.contains("bad.incomplete is taken)"),
                before == 2,
                "{said}"
            );
            let mut want = large.clone();
            want[3 * 512..4 * 512].fill(0);
            assert!(to.read("d/bad.incomplete") == want);
            assert!(said.contains(
                "\n  1 damaged file saved as NAME.incomplete, as far as it can be read\n  \
                 2 damaged files skipped\n  1 file saved with .unverified in its name: "
            ));
            assert!(
                said.contains("\n  4 good files left out: --rescue --all copies them too\n"),
                "{said}"
            );
            assert_eq!(to.holds().contains(&"l -> a".to_owned()), before > 0);
        }
    }

    #[test]
    fn r7_a_rescued_part_takes_no_name_of_the_image_s_or_of_a_file_that_is_there() {
        let to = Scratch::new("part-names");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("a.incomplete"), b"mine").unwrap();
        let bad = data(PIECE);
        let img = TestTree::new()
            .file_bad("a", &bad, 512, &[1])
            .file_bad("b", &bad, 512, &[1])
            .file("B.incomplete", b"the image's own")
            .file_bad("c", &bad, 512, &[1])
            .no_inode("C.incomplete")
            .file_bad("d", &bad, 512, &[1])
            .file_of("d.incomplete", 1 << 60);
        let how = How {
            max_output: 1 << 20,
            ..RESCUE
        };
        let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            [
                "B.incomplete",
                "a.incomplete",
                "a.incomplete-2",
                "b.incomplete-2",
                "bcm-skipped.txt",
                "c.incomplete-2",
                "d.incomplete-2"
            ]
        );
        assert_eq!(to.read("a.incomplete"), b"mine");
        assert_eq!(to.read("B.incomplete"), b"the image's own");
    }

    #[test]
    fn a_part_s_name_is_compared_folded_whole() {
        // a sigma ends the name as `\u{3c2}`, and is `\u{3c3}` before `.incomplete`
        let to = Scratch::new("sigma");
        let img = TestTree::new()
            .file_cut("\u{391}\u{3a3}", &[7; 3 * PIECE], PIECE)
            .file("\u{391}\u{3a3}.incomplete", b"the image's own")
            .file("z", b"1");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.read("\u{391}\u{3a3}.incomplete"), b"the image's own");
        let part = to.read("\u{391}\u{3a3}.incomplete-2");
        assert_eq!(part[..PIECE], [7; PIECE]);
        assert_eq!(part[PIECE..], [0; 2 * PIECE]);
        assert_eq!(to.holds().len(), 4);
    }

    /// The system, which tells every name, and makes a file at @taken with it.
    fn while_somebody_makes(made: &RefCell<Vec<String>>, taken: Option<PathBuf>) -> impl Host {
        Making(
            move |at: BorrowedFd<'_>, name: &[u8]| -> io::Result<Box<dyn Out>> {
                let out = System.create(at, name)?;
                if let Some(taken) = &taken {
                    std::fs::write(taken, b"somebody's")?;
                }
                made.borrow_mut().push(escape(name));
                Ok(out)
            },
        )
    }

    #[test]
    fn every_file_gets_its_name_only_when_it_is_whole() {
        let to = Scratch::new("pieces");
        let made = RefCell::default();
        let large = [7; PIECE + 1];
        let img = TestTree::new()
            .file("empty", b"")
            .file("large", &large)
            .file("small", &[7; PIECE]);
        let (code, said) = exported_by(&while_somebody_makes(&made, None), &img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            made.into_inner(),
            ["empty.incomplete", "large.incomplete", "small.incomplete"]
        );
        assert_eq!(to.holds(), ["empty", "large", "small"]);
        assert_eq!(to.read("large"), large);
        let time = std::fs::metadata(to.0.join("large")).unwrap().modified();
        assert_eq!(time.unwrap(), UNIX_EPOCH + Duration::from_secs(1));
    }

    #[test]
    fn a_whole_file_whose_name_was_taken_meanwhile_keeps_the_part_s() {
        let to = Scratch::new("taken");
        let made = RefCell::default();
        let img = TestTree::new().file("f", &[7; 2 * PIECE]);
        let taken = while_somebody_makes(&made, Some(to.0.join("f")));
        let (code, said) = exported_by(&taken, &img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.read("f"), b"somebody's");
        assert_eq!(to.read("f.incomplete"), [7; 2 * PIECE]);
        let part = to.0.join("f.incomplete").display().to_string();
        let lines = lines(&said);
        assert!(
            lines[0].starts_with(&format!(
                "not written: /f: all of it is in {part}, which could not be renamed: "
            )),
            "{said}"
        );
        assert_eq!(
            lines[1..],
            [
                "Export finished with errors.",
                "  1 problem with writing to the target",
                "  (list: bcm-skipped.txt)"
            ]
        );
    }

    #[test]
    fn a_large_file_that_is_there_already_ends_the_export_before_it_is_read() {
        let to = Scratch::new("there");
        let made = RefCell::default();
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("f"), b"mine").unwrap();
        let img = TestTree::new().file("f", &[7; 2 * PIECE]).file("g", b"1");
        let (code, said) = exported_by(&while_somebody_makes(&made, None), &img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(made.into_inner(), [""; 0]);
        assert_eq!(to.holds(), ["f"]);
        assert_eq!(to.read("f"), b"mine");
    }

    const KILLED: &str = "BCM_TEST_EXPORT_KILLED";

    /// The other process of the next test: it writes the first piece of `f`, then
    /// waits to be killed. Without its variable it is no test.
    #[test]
    fn killed_half_way() {
        let Some(dir) = std::env::var_os(KILLED) else {
            return;
        };
        struct Stuck(Box<dyn Out>, u32);
        impl Out for Stuck {
            fn write(&mut self, data: &[u8]) -> io::Result<()> {
                self.1 += 1;
                if self.1 == 2 {
                    std::thread::sleep(Duration::from_secs(60));
                }
                self.0.write(data)
            }

            fn finish(self: Box<Self>) -> io::Result<File> {
                self.0.finish()
            }
        }
        let img = TestTree::new()
            .file("a", b"1")
            .file("f", &[7; 3 * PIECE])
            .file("z", b"1");
        let stuck = Making(
            |at: BorrowedFd<'_>, name: &[u8]| -> io::Result<Box<dyn Out>> {
                Ok(Box::new(Stuck(System.create(at, name)?, 0)))
            },
        );
        let _ = ended(|report| export(&img, &stuck, &[], dir.as_ref(), WHOLE, report));
    }

    #[test]
    fn a_killed_export_leaves_no_part_under_the_file_s_name() {
        let to = Scratch::new("killed");
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "export::tests::killed_half_way"])
            .env(KILLED, &to.0)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let has_part =
            |name: &str| std::fs::metadata(to.0.join(name)).is_ok_and(|m| m.len() == PIECE as u64);
        for _ in 0..3000 {
            if has_part("f") || has_part("f.incomplete") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(to.holds(), ["a", "f.incomplete"]);
        assert_eq!(to.read("f.incomplete"), [7; PIECE]);
    }

    #[test]
    fn of_a_damaged_image_only_the_file_with_an_absurd_size_is_left_out() {
        let img = || {
            TestTree::new()
                .file("a", b"one")
                .file_of("b", 1 << 60)
                .file("c", b"three")
        };
        let limited = |img: &TestTree, to: &Scratch, max_output, rescue| {
            let how = How {
                max_output,
                rescue,
                all: rescue,
            };
            ended(|report| export(img, &System, &[], &to.0, how, report))
        };
        for (img, unread, rescue) in [
            (img().damaged(), 0, false),
            (img().damaged(), 0, true),
            (img().no_inode("d"), 1, false),
            (img().no_inode("d"), 1, true),
        ] {
            let to = Scratch::new("absurd");
            let (code, said) = limited(&img, &to, 1000, rescue);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["a", "bcm-skipped.txt", "c"]);
            let line =
                "too large: /b: 1152921504606846976 bytes, more than the output limit of 1000";
            assert_eq!(list(&to).last().map(String::as_str), Some(line));
            assert!(said.contains(&format!("bcm: {line}\n")), "{said}");
            assert!(said.contains("\n  1 file left out because of the output limit\n"));
            assert_eq!(said.matches(" damaged file").count(), unread, "{said}");
            assert!(said.contains(" with --no-limit or a larger --max-output."));

            // the sum of the others is still checked
            let to = Scratch::new("absurd-sum");
            let (code, said) = limited(&img, &to, 7, rescue);
            assert_eq!(code, 8, "{said}");
            assert!(!to.0.exists());
            assert!(said.contains("/: 8 bytes (holes included), more than the output limit of 7;"));
            assert!(said.contains("export its directories one at a time, or if they look right"));
            assert!(said.contains("--no-limit"), "{said}");
        }
        let to = Scratch::new("absurd-good");
        let (code, said) = limited(&img(), &to, 1000, true);
        assert_eq!(code, 8, "{said}");
        assert!(!to.0.exists());
        assert!(said.contains("--no-limit") && !said.contains("not read"));
    }

    #[test]
    fn only_what_a_rescue_saves_counts_towards_the_limit() {
        let bad = data(3 * PIECE);
        let size = bad.len() as u64;
        // good, and far more than the limit; the holes are not read
        let img = TestTree::new()
            .file("a", &data(9 * PIECE))
            .file_of("b", 1 << 60)
            .file_bad("c", &bad, 512, &[3])
            .file_bad("d", &bad, 512, &[3])
            .file("e", b"small")
            .unverified("e")
            .file_of("f", 1 << 60)
            .unverified("f");
        for (max_output, saved, past) in [
            (
                2 * size + 5,
                &["c.incomplete", "d.incomplete", "e.unverified"][..],
                &["f"][..],
            ),
            (size + 5, &["c.incomplete", "e.unverified"], &["d", "f"]),
            (size - 1, &["e.unverified"], &["c", "d", "f"]),
        ] {
            let how = How {
                max_output,
                all: false,
                ..RESCUE
            };
            let to = Scratch::new("limit-rescue");
            let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
            assert_eq!(code, 6, "{said}");
            let mut held = to.holds();
            held.retain(|name| name != "bcm-skipped.txt");
            assert_eq!(held, saved);
            let list = list(&to);
            let large: Vec<_> = list
                .iter()
                .filter(|l| l.starts_with("too large: /"))
                .collect();
            let large: Vec<_> = large.iter().map(|l| &l[12..13]).collect();
            assert_eq!(large, past, "{said}");
            assert!(said.contains("\n  2 good files left out: "), "{said}");
        }
        assert!(img.reads() < 200, "{}", img.reads());
    }

    #[test]
    fn what_a_terminal_takes_as_a_command_is_escaped_in_host_paths() {
        let name = "\u{9b}31m\u{7f}";
        let shown = "\\xc2\\x9b31m\\x7f";
        let img = TestTree::new()
            .dir(name)
            .file_cut(&format!("{name}/part"), &[7; 2 * PIECE], PIECE)
            .file(&format!("{name}/there"), b"1");
        for (host, how, line) in [
            (&System as &dyn Host, RESCUE, "part.incomplete, "),
            (
                &disk_with(PIECE, io::ErrorKind::StorageFull),
                WHOLE,
                "there: ",
            ),
        ] {
            let to = Scratch::new("control");
            let (_, said) = ended(|report| export(&img, host, &[], &to.0, how, report));
            assert!(said.contains(shown) && said.contains(line), "{said}");
            assert!(!said.contains(['\u{9b}', '\u{7f}']), "{said}");
        }
        let to = Scratch::new("control-there");
        std::fs::create_dir_all(to.0.join(name)).unwrap();
        let (_, said) = exported(&img, &to);
        assert!(said.contains(shown), "{said}");
        assert!(!said.contains(['\u{9b}', '\u{7f}']), "{said}");
    }

    /// A new file on a disk that takes no name of a part, as one of short names.
    fn no_part(at: BorrowedFd<'_>, name: &[u8]) -> io::Result<Box<dyn Out>> {
        match name.ends_with(b".incomplete") {
            true => Err(Errno::NAMETOOLONG.into()),
            false => System.create(at, name),
        }
    }

    #[test]
    fn r6_a_part_that_cannot_have_a_name_is_not_kept() {
        let img = TestTree::new()
            .file_cut("x", &[7; 2 * PIECE], PIECE)
            .file("y", &[7; 2 * PIECE])
            .file_bad("z", &[7; PIECE], 512, &[1]);
        for (how, end) in [
            (WHOLE, ": damaged: reading file data: EIO\n"),
            (
                RESCUE,
                "EIO; what could be read was not kept, as no NAME.incomplete can be made\n",
            ),
        ] {
            let to = Scratch::new("no-part");
            let made = RefCell::new(Vec::<String>::new());
            let make = Making(
                |at: BorrowedFd<'_>, name: &[u8]| -> io::Result<Box<dyn Out>> {
                    let out = no_part(at, name)?;
                    made.borrow_mut().push(escape(name));
                    Ok(out)
                },
            );
            let (code, said) = ended(|report| export(&img, &make, &[], &to.0, how, report));
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcm-skipped.txt", "y"]);
            assert_eq!(said.matches(end).count(), 2, "{said}");
            // R6: not even for a moment
            let short = "bcm-1.tmp";
            assert_eq!(*made.borrow(), [short, short, short, "bcm-skipped.txt"]);
        }
    }

    #[test]
    fn r4_r6_r7_a_file_whose_name_is_too_long_for_a_tag_is_saved_under_a_shorter_one() {
        let (x, large) = ("x".repeat(250), data(3 * PIECE));
        let name = |last: &str| format!("{x}{last}");
        let short = |tag: &str, n: usize| format!("{}{tag}", "x".repeat(n));
        let mut part = large.clone();
        part[512..1024].fill(0);
        let img = TestTree::new()
            .file_bad(&name("1.jpg")[1..], &large, 512, &[1])
            .file_bad(&name("2.jpg")[1..], &large, 512, &[1])
            .file(&name("3.jpg")[1..], &large)
            .unverified(&name("3.jpg")[1..])
            .file(&name("4.jpg")[1..], b"small")
            .unverified(&name("4.jpg")[1..])
            .file(&name("5.jpg")[1..], &large);
        let to = Scratch::new("long");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        let saved = [
            (short(".jpg.incomplete", 240), &part[..]),
            (short(".jpg.incomplete-2", 238), &part[..]),
            (short(".unverified.jpg", 240), &large[..]),
            (short(".unverified-2.jpg", 238), b"small"),
            (name("5.jpg")[1..].to_owned(), &large[..]),
        ];
        assert_eq!(to.holds().len(), saved.len() + 1, "{said}");
        for (name, data) in &saved {
            assert!(to.read(name) == *data, "{name}");
        }
        // the list has the name it had, and the one it has now
        let list = list(&to);
        for (line, (n, (now, _))) in list.iter().zip([1, 2, 3, 4].iter().zip(&saved)) {
            assert!(line.contains(&format!(": /{}{n}.jpg: ", &x[1..])), "{line}");
            assert!(line.contains(&format!(" is in {now}")), "{line}");
        }
    }

    #[test]
    fn a_full_disk_ends_the_export_at_once() {
        let img = TestTree::new()
            .file("a", &[1; PIECE])
            .file_cut("b", b"unreadable", 0)
            .file("c", &[2; 3 * PIECE])
            .file("d", b"small");
        for full in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
            let to = Scratch::new("full");
            let (code, said) = exported_by(&disk_with(2 * PIECE, full), &img, &to);
            assert_eq!(code, 3, "{said}");
            assert_eq!(to.holds(), ["a"]);
            let c = to.0.join("c").display().to_string();
            let lines = lines(&said);
            assert!(lines[0].starts_with("not read: /b: "), "{said}");
            assert!(lines[1].starts_with(&format!("Export stopped at /c: {c}: ")));
            assert!(lines[1].ends_with(". What comes after it was not copied; links come last."));
            assert_eq!(lines[2], "  1 file copied");
            assert!(
                lines[4].starts_with("  (the list of them could not be written: "),
                "{said}"
            );
            assert_eq!(lines[3], "  1 damaged file skipped");
            assert_eq!(lines.len(), 6);
        }
    }

    /// The system, but that a file of these many bytes shows only when it is closed
    /// that it was not stored; and whether that of each file was waited for.
    struct TellsLate(u64, io::ErrorKind, RefCell<Vec<bool>>);

    impl Host for TellsLate {
        fn close(&self, file: File, wait: bool) -> io::Result<()> {
            self.2.borrow_mut().push(wait);
            match file.metadata()?.len() == self.0 {
                true => Err(self.1.into()),
                false => System.close(file, wait),
            }
        }
    }

    #[test]
    fn an_error_that_comes_only_with_the_close_is_not_lost() {
        let large = data(2 * PIECE);
        let img = TestTree::new()
            .file("a", b"1")
            .file("b", &large)
            .file("z", b"four");
        for (size, name) in [(4, "z"), (large.len() as u64, "b")] {
            let to = Scratch::new("late");
            let late = TellsLate(size, io::ErrorKind::Other, RefCell::default());
            let (code, said) = exported_by(&late, &img, &to);
            assert_eq!(code, 3, "{said}");
            assert!(said.contains(&format!("bcm: not written: /{name}: ")));
            let mut want = vec!["a", "b", "bcm-skipped.txt", "z"];
            want.retain(|n| *n != name);
            assert_eq!(to.holds(), want);
            assert_eq!(*late.2.borrow(), [false, true, false, true]);
        }

        // a full one ends the export, as when a write says so
        let to = Scratch::new("late-full");
        let late = TellsLate(1, io::ErrorKind::StorageFull, RefCell::default());
        let (code, said) = exported_by(&late, &img, &to);
        assert_eq!(code, 3, "{said}");
        assert!(said.contains("Export stopped at /a: "), "{said}");
        assert_eq!(to.holds(), [""; 0]);
    }

    #[test]
    fn an_export_that_stopped_says_so_with_nothing_else_to_name() {
        let to = Scratch::new("stopped");
        let img = TestTree::new().dir("d").file("d/a", &[1; PIECE]);
        let full = disk_with(0, io::ErrorKind::StorageFull);
        let (code, said) = exported_by(&full, &img, &to);
        assert_eq!(code, 3, "{said}");
        assert!(said.starts_with("bcm: Export stopped at /d/a: "), "{said}");
        assert_eq!(said.lines().count(), 1);
        assert_eq!(to.holds(), ["d/"]);
    }

    #[test]
    fn the_list_of_an_export_that_stopped_says_that_it_ends_there() {
        let to = Scratch::new("stopped-list");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("y"), b"mine").unwrap();
        let img = unreadable(101).file("y", b"1").file_cut("yy", b"2", 0);
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        let text = list(&to);
        assert_eq!(
            text[0],
            "The export stopped at /y: what comes after it is not listed; links come last."
        );
        assert_eq!(text.len(), 102);
        assert!(text[101].starts_with("not read: /f100: "));
        assert!(said.contains("\nbcm: Export stopped at /y: "));
        assert!(said.contains("; nothing is overwritten, so export into an empty folder. What"));
        assert!(!said.contains("yy"));
    }

    #[test]
    fn an_existing_file_is_left_alone_and_ends_the_export() {
        let to = Scratch::new("exists");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("b"), b"mine").unwrap();
        let img = TestTree::new()
            .file("a", b"1")
            .file("b", b"2")
            .file("c", b"3");
        assert_eq!(exported(&img, &to).0, 3);
        assert_eq!(to.holds(), ["a", "b"]);
        assert_eq!(to.read("b"), b"mine");
    }

    #[test]
    fn a_directory_or_a_link_that_is_there_ends_the_export_too() {
        for img in [
            TestTree::new().file("a", b"1").dir("b").file("b/f", b"2"),
            TestTree::new().file("a", b"1").symlink("b", b"a"),
        ] {
            let to = Scratch::new("exists-too");
            std::fs::create_dir_all(to.0.join("b")).unwrap();
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 3, "{said}");
            assert!(said.contains("Export stopped at /b: "), "{said}");
            assert!(
                said.contains("; nothing is overwritten, so export into an empty folder. "),
                "{said}"
            );
            assert_eq!(to.holds(), ["a", "b/"]);
        }
    }

    #[test]
    fn each_name_of_a_file_becomes_a_file_of_its_own() {
        let to = Scratch::new("hard-links");
        let large = data(2 * PIECE);
        let img = TestTree::new()
            .file("a", b"1")
            .file("b", &large)
            .dir("d")
            .loop_to("d/a", "a")
            .loop_to("d/b", "b");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(to.holds(), ["a", "b", "d/", "d/a", "d/b"]);
        assert_eq!(to.read("d/a"), b"1");
        assert!(to.read("d/b") == large);
        for path in ["a", "b", "d/a", "d/b"] {
            assert_eq!(std::fs::metadata(to.0.join(path)).unwrap().nlink(), 1);
        }
    }

    /// Too long for a Mac too, whether it counts bytes or characters.
    /// The system with a Finder that makes its file in a new folder: at once, or just
    /// before that of the image gets its name.
    struct Finder(bool);

    impl Finder {
        fn comes(at: BorrowedFd<'_>) {
            drop(System.create(at, FINDERS));
        }
    }

    impl Host for Finder {
        fn make_dir(&self, at: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
            System.make_dir(at, name)?;
            if self.0 {
                Self::comes(System.open_dir(at, name)?.as_fd());
            }
            Ok(())
        }

        fn rename(&self, at: BorrowedFd<'_>, from: &[u8], to: &[u8]) -> io::Result<()> {
            if to == FINDERS {
                Self::comes(at);
            }
            System.rename(at, from, to)
        }
    }

    #[test]
    fn a_file_that_finder_makes_does_not_end_the_export() {
        let img = TestTree::new()
            .dir("d")
            .file("d/.DS_Store", b"the image's")
            .file("d/z", b"1");
        for at_once in [true, false] {
            let to = Scratch::new("finder");
            let (code, said) = exported_by(&Finder(at_once), &img, &to);
            assert_eq!(code, 7, "{said}");
            assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "d/.DS_Store", "d/z"]);
            assert_eq!(to.read("d/.DS_Store"), b"", "Finder's own");
            assert!(
                said.contains("bcm: left out: /d/.DS_Store: Finder has made"),
                "{said}"
            );
        }

        // any other file that is there ends it
        let to = Scratch::new("not-finder");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("a"), b"mine").unwrap();
        let (code, _) = exported(&TestTree::new().file("a", b"1"), &to);
        assert_eq!((code, to.read("a")), (3, b"mine".to_vec()));
    }

    #[test]
    fn a_name_that_is_too_long_is_left_out() {
        let to = Scratch::new("name");
        let img = TestTree::new()
            .file("a", b"1")
            .file(&"\u{e9}".repeat(300), b"2")
            .file_cut("b", b"3", 0);
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a", "bcm-skipped.txt"]);
        let lines = lines(&said);
        assert!(lines[1].starts_with("left out: /\u{e9}"), "{said}");
        assert_eq!(
            lines[2..],
            [
                "Export finished with errors.",
                "  1 file copied",
                "  1 damaged file skipped",
                "  1 entry left out with all in it: the target does not take its name, or not twice",
                "  (list: bcm-skipped.txt)",
                "To save what can be read of the skipped file, run it again with --rescue.",
            ]
        );
    }

    /// @n files that cannot be read, and one that can.
    fn unreadable(n: usize) -> TestTree {
        (0..n).fold(TestTree::new().file("z", b"last"), |img, i| {
            img.file_cut(&format!("f{i:03}"), b"x", 0)
        })
    }

    #[test]
    fn r3_all_failures_are_in_the_list_and_the_first_hundred_said() {
        for n in [1, 100, 101] {
            let to = Scratch::new("many");
            let (code, said) = exported(&unreadable(n), &to);
            assert_eq!(code, 6);
            assert_eq!(to.holds(), ["bcm-skipped.txt", "z"]);
            let (said, list) = (lines(&said), list(&to));
            assert_eq!(list.len(), n);
            assert_eq!(
                list[n - 1],
                format!("not read: /f{:03}: damaged: reading file data: EIO", n - 1)
            );
            assert_eq!(said[..n.min(100)], list[..n.min(100)]);
            // past the first hundred one line says that there are more
            let more = "not read: more, only counted from here on";
            assert_eq!(said.contains(&more), n > 100);
            assert_eq!(said.len(), n.min(101) + 5);
        }
    }

    #[test]
    fn the_list_overwrites_no_file() {
        let to = Scratch::new("list-taken");
        let img = unreadable(101).file("bcm-skipped.txt", b"the image's own");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6);
        assert_eq!(to.read("bcm-skipped.txt"), b"the image's own");
        assert!(said.contains("\n  101 damaged files skipped\n  (list: bcm-skipped-2.txt)\n"));
        assert!(
            to.read("bcm-skipped-2.txt")
                .starts_with(b"not read: /f000: ")
        );
    }

    #[test]
    fn the_list_has_no_name_of_the_image_s_whether_that_was_copied_or_not() {
        let to = Scratch::new("list-name");
        let img = unreadable(101)
            .file_cut("BCM-skipped.txt", b"unreadable", 0)
            .no_inode("bcm-skipped-2.txt")
            .dir("d")
            .file("d/bcm-skipped-3.txt", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6);
        assert_eq!(
            to.holds(),
            ["bcm-skipped-3.txt", "d/", "d/bcm-skipped-3.txt", "z"]
        );
        assert!(said.contains("\n  103 damaged files skipped\n  (list: bcm-skipped-3.txt)\n"));

        let to = Scratch::new("list-no-name");
        let taken = (2..=MAX_FREE_NAMES).map(|n| format!("bcm-skipped-{n}.txt"));
        let img = taken.fold(TestTree::new().no_inode("bcm-skipped.txt"), |img, n| {
            img.no_inode(&n)
        });
        let (code, said) = exported(&img.no_inode("one more"), &to);
        assert_eq!(code, 6);
        assert_eq!(to.holds(), [""; 0]);
        assert!(said.contains("\n  (the list of them could not be written: "));
        assert!(said.contains(": bcm-skipped.txt and 99 names like it are taken)\n"));
    }

    #[test]
    fn r3_special_files_do_not_hide_the_files_that_could_not_be_read() {
        let to = Scratch::new("pipes");
        let links = (0..150).fold(TestTree::new().dir("bin").dir("home"), |img, i| {
            img.pipe(&format!("bin/p{i:03}"))
        });
        let img = links
            .file_cut("home/a", b"1", 0)
            .file_cut("home/b", b"2", 0);
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        let list = list(&to);
        assert!(list[0].starts_with("not read: /home/a: "), "{said}");
        assert!(list[1].starts_with("not read: /home/b: "), "{said}");
        assert_eq!(list[2], "not supported: /bin/p000: a special file");
        assert_eq!(list.len(), 152);
        assert!(said.contains(
            "\n  2 damaged files skipped\n  \
             150 special files (pipes, sockets, devices) left out\n  \
             (list: bcm-skipped.txt)\n"
        ));
    }

    #[test]
    fn a_list_that_cannot_be_written_is_said_and_changes_no_code() {
        let to = Scratch::new("list-full");
        let full = disk_with(100, io::ErrorKind::StorageFull);
        let (code, said) = exported_by(&full, &unreadable(101), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["z"]);
        let file = to.0.join("bcm-skipped.txt").display().to_string();
        assert!(said.contains(&format!(
            "\n  101 damaged files skipped\n  (the list of them could not be written: {file}: "
        )));
    }

    #[test]
    fn a_kind_that_is_not_supported_is_counted_and_no_error() {
        let to = Scratch::new("skipped");
        let img = TestTree::new().file("a", b"1").pipe("p");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0);
        assert_eq!(
            lines(&said),
            [
                "not supported: /p: a special file",
                "Export finished. 1 file copied.",
                "  1 special file (a pipe, socket or device) left out",
            ]
        );
        assert_eq!(to.holds(), ["a"]);
    }

    #[test]
    fn an_unreadable_top_exports_nothing() {
        let to = Scratch::new("top");
        let (code, said) = exported(&TestTree::new().cut_dir(""), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            said,
            "bcm: Export finished, but nothing was copied: /: reading a directory: EIO\n"
        );
        assert!(!to.0.exists());

        // the inode of what is to be exported
        let img = TestTree::new().no_inode("d");
        let (code, said) =
            ended(|report| export(&img, &System, &[b"d".to_vec()], &to.0, WHOLE, report));
        assert_eq!(code, 6, "{said}");
        let last = "bcm: Export finished, but nothing was copied: inode 1:";
        assert!(said.starts_with(last), "{said}");
        assert!(!to.0.exists());

        // not a folder, or nobody can tell
        for (index, want) in [("extents", 2), ("inodes", 6), (crate::doubt::ALL, 6)] {
            let img = TestTree::new().file("f", b"1").unverified_by("f", index);
            let (code, said) =
                ended(|report| export(&img, &System, &[b"f".to_vec()], &to.0, WHOLE, report));
            assert_eq!(code, want, "{index}: {said}");
            assert!(said.contains("/f: not a directory"), "{said}");
            assert_eq!(said.contains("nothing was copied: "), want == 6, "{said}");
        }

        // on a sound image it is only a wrong path
        let img = TestTree::new();
        let (code, said) =
            ended(|report| export(&img, &System, &[b"d".to_vec()], &to.0, WHOLE, report));
        assert_eq!((code, said.lines().count()), (5, 1), "{said}");
        assert!(!said.contains("Export"), "{said}");
    }

    /// Everything another export would be right to leave alone: the mode and time
    /// of @path in @to.
    fn attributes(to: &Scratch, path: &str) -> (u32, i64) {
        let m = to.0.join(path).symlink_metadata().unwrap();
        (m.mode() & 0o7777, m.mtime())
    }

    #[test]
    fn modes_and_times_are_set_but_no_right_of_somebody_else() {
        let to = Scratch::new("modes");
        let large = data(2 * PIECE);
        let img = TestTree::new()
            .dir("d")
            .perm("d", 0o3555)
            .dir("d/closed")
            .perm("d/closed", 0)
            .file("d/closed/f", b"1")
            .perm("d/closed/f", 0o4755)
            .symlink("d/closed/l", b"f")
            .file("d/large", &large)
            .perm("d/large", 0o2440)
            .dir("open")
            .perm("open", 0o777)
            .symlink("open/l", b"nowhere");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            said,
            "bcm: Export finished. 2 files copied.\n  2 links copied\n"
        );
        assert_eq!(attributes(&to, "d"), (0o555, 1));
        assert_eq!(attributes(&to, "d/closed"), (0, 1));
        assert_eq!(attributes(&to, "d/large"), (0o440, 1));
        assert_eq!(attributes(&to, "open"), (0o777, 1));
        assert_eq!(attributes(&to, "open/l").1, 1);
        to.unlock();
        assert_eq!(attributes(&to, "d/closed/f"), (0o755, 1));
        assert!(to.read("d/large") == large);
    }

    #[test]
    fn an_export_that_stopped_gives_its_folders_their_modes() {
        let to = Scratch::new("stopped-modes");
        let img = TestTree::new()
            .dir("d")
            .perm("d", 0o750)
            .file("d/a", &[1; PIECE]);
        let (code, _) = exported_by(&disk_with(0, io::ErrorKind::StorageFull), &img, &to);
        assert_eq!(code, 3);
        assert_eq!(attributes(&to, "d"), (0o750, 1));
    }

    #[test]
    fn links_are_written_as_they_are() {
        let to = Scratch::new("links");
        let targets: [&[u8]; 6] = [
            b"/etc/passwd",
            b"../../out",
            b"nowhere",
            b"d",
            b"..",
            b"a//b/./c ",
        ];
        let img = targets
            .iter()
            .enumerate()
            .fold(TestTree::new().dir("d"), |img, (i, t)| {
                img.symlink(&format!("l{i}"), t)
            });
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        for (i, t) in targets.iter().enumerate() {
            let is = std::fs::read_link(to.0.join(format!("l{i}"))).unwrap();
            assert_eq!(is.as_os_str().as_bytes(), *t);
        }
    }

    #[test]
    fn a_link_too_long_for_the_target_is_left_out_alone() {
        let to = Scratch::new("long-link");
        let img = TestTree::new()
            .symlink("a", &[b'x'; 5000])
            .symlink("b", b"f")
            .file("f", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 7, "{said}");
        assert_eq!(to.holds(), ["b -> f", "bcm-skipped.txt", "f"]);
        assert!(list(&to)[0].starts_with(
            "left out: /a: the target does not take this name, or not a link to a path of 5000 \
             bytes: "
        ));
    }

    #[test]
    fn r1_r2_a_link_that_is_not_known_to_be_good_is_not_written_as_one() {
        let img = TestTree::new()
            .damaged()
            .symlink("a", b"good")
            .bad_symlink("b")
            .symlink("c", b"wrong")
            .doubtful("c", 0)
            .symlink("d.x", b"maybe")
            .unverified("d.x");
        let to = Scratch::new("bad-links");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a -> good", "bcm-skipped.txt"]);
        assert!(said.contains("\n  1 link copied\n  2 damaged files skipped\n  1 file skipped "));

        let to = Scratch::new("bad-links-rescue");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            ["a -> good", "bcm-skipped.txt", "d.unverified.x -> maybe"]
        );
    }

    #[test]
    fn r1_a_link_with_a_lost_target_or_a_wrong_entry_is_never_written() {
        let img = TestTree::new()
            .damaged()
            .symlink("counted", b"to")
            .doubtful("counted", 512)
            .symlink("cut", b"to\0\0")
            .symlink("cut-off", b"to")
            .cut_off_file("cut-off")
            .symlink("empty", b"")
            .symlink("ended", b"to\0")
            .symlink("good", b"to")
            .symlink("lost", b"\0\0")
            .loop_to("wrong", "good")
            .wrong_entry("wrong");
        for rescue in [false, true] {
            let to = Scratch::new("lost-links");
            let (code, said) = match rescue {
                true => rescued(&img, &to),
                false => exported(&img, &to),
            };
            assert_eq!(code, 6, "{said}");
            assert_eq!(
                to.holds(),
                ["bcm-skipped.txt", "ended -> to", "good -> to"],
                "{said}"
            );
            let list = list(&to);
            assert_eq!(list.len(), 6, "{list:?}");
            assert_eq!(
                list[0],
                "not read: /counted: damaged: its extents are wrong"
            );
            assert!(list[5].starts_with("not read: /wrong: damaged: its inode names another"));
        }
    }

    #[test]
    fn r2_what_is_in_a_folder_with_a_wrong_entry_is_saved_as_not_verified() {
        let img = TestTree::new()
            .dir("d")
            .perm("d", 0o777)
            .wrong_entry("d")
            .symlink("d/l", b"to")
            .file("d/large", &data(2 * PIECE))
            .dir("d/sub")
            .symlink("d/sub/l", b"to")
            .dir("good")
            .perm("good", 0o777);
        let to = Scratch::new("wrong-folder");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "d/", "d/sub/", "good/"]);
        assert_eq!(attributes(&to, "good"), (0o777, 1));
        let (mode, time) = attributes(&to, "d");
        assert_eq!(mode, 0o700, "its inode may be another folder's");
        assert_ne!(time, 1);

        let saved = [
            "bcm-skipped.txt",
            "d/",
            "d/l.unverified -> to",
            "d/large.unverified",
            "d/sub/",
            "d/sub/l.unverified -> to",
        ];
        for all in [true, false] {
            let to = Scratch::new("wrong-folder-rescue");
            let how = How { all, ..RESCUE };
            let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
            assert_eq!(code, 6, "{said}");
            let mut held = to.holds();
            held.retain(|p| p != "good/");
            assert_eq!(held, saved, "{said}");
            assert_eq!(attributes(&to, "d").0, 0o700);
        }
    }

    #[test]
    fn r2_a_large_file_that_is_cut_off_or_has_a_wrong_entry_leaves_no_part() {
        let large = data(3 * PIECE);
        let img = TestTree::new()
            .file("cut-off", &large)
            .cut_off_file("cut-off")
            .file("wrong", &large)
            .wrong_entry("wrong")
            .pipe("wrong-pipe")
            .wrong_entry("wrong-pipe");
        let to = Scratch::new("large-doubt");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt"]);
        assert_eq!(list(&to).len(), 3, "{said}");

        let to = Scratch::new("large-doubt-rescue");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            ["bcm-skipped.txt", "cut-off.incomplete", "wrong.incomplete"]
        );
        assert!(to.read("wrong.incomplete") == large);
    }

    #[test]
    fn nothing_is_written_through_a_link_of_the_image_s() {
        let outside = Scratch::new("outside");
        std::fs::create_dir(&outside.0).unwrap();
        let out = outside.0.as_os_str().as_bytes();
        let img = TestTree::new()
            .symlink("A", out)
            .dir("a")
            .file("a/f", b"1")
            .dir("a/d")
            .file("a/d/large", &data(3 * PIECE));
        for host in [&System as &dyn Host, &AppleLike] {
            let to = Scratch::new("through");
            let (code, said) = exported_by(host, &img, &to);
            let mut held = to.holds();
            held.retain(|p| p.starts_with("a/"));
            assert_eq!(held, ["a/", "a/d/", "a/d/large", "a/f"]);
            // here a Mac, or a test on one, has only the folder
            let link =
                to.0.join("A")
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_symlink());
            assert_eq!(code, if link { 0 } else { 7 }, "{said}");
            let same = "left out: /A: in the target this is the same name as /a\n";
            assert_eq!(said.contains(same), !link, "{said}");
        }
        assert_eq!(outside.holds(), [""; 0]);
    }

    #[test]
    fn a_rescue_goes_through_no_link_that_is_there() {
        let (to, outside) = (Scratch::new("there-link"), Scratch::new("there-outside"));
        for dir in [&to, &outside] {
            std::fs::create_dir(&dir.0).unwrap();
        }
        symlink(&outside.0, to.0.join("d")).unwrap();
        let img = TestTree::new()
            .dir("d")
            .file_bad("d/f", &data(PIECE), 512, &[1])
            .dir("d/e")
            .file_bad("d/e/f", &data(PIECE), 512, &[1]);
        let how = How {
            all: false,
            ..RESCUE
        };
        let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
        assert_eq!(code, 3, "{said}");
        assert_eq!(outside.holds(), [""; 0]);
        assert!(said.contains("not written: /d/f: "), "{said}");
    }

    #[test]
    fn of_names_that_are_one_in_the_target_the_first_is_written() {
        let to = Scratch::new("same-names");
        let large = data(2 * PIECE);
        let img = TestTree::new()
            .file("README", b"first")
            .file("Readme", b"second")
            .file("readme", &large)
            .dir("D")
            .file("D/x", b"1")
            .dir("d")
            .file("d/y", b"2")
            .dir("d/e")
            .symlink("d/e/l", b"x")
            .symlink("L", b"1")
            .symlink("l", b"2")
            .file("z", b"last");
        let (code, said) = exported_by(&AppleLike, &img, &to);
        assert_eq!(code, 7, "{said}");
        assert_eq!(
            to.holds(),
            ["D/", "D/x", "L -> 1", "README", "bcm-skipped.txt", "z"]
        );
        assert_eq!(to.read("README"), b"first");
        assert_eq!(
            list(&to),
            [
                "left out: /Readme: in the target this is the same name as /README",
                "left out: /d: in the target this is the same name as /D; what is in it, 3 in \
                 all, is left out too",
                "left out: /readme: in the target this is the same name as /README",
                "left out: /l: in the target this is the same name as /L",
            ]
        );
        assert!(
            said.contains("\n  4 entries left out with all in them: "),
            "{said}"
        );
    }

    #[test]
    fn a_name_that_is_not_text_is_left_out_where_the_target_wants_text() {
        let img = TestTree::new()
            .file_named(b"a\xff", b"1")
            .file_named(b"b\xff", &data(2 * PIECE))
            .file("c", b"3");
        let to = Scratch::new("not-text");
        let (code, said) = exported_by(&AppleLike, &img, &to);
        assert_eq!(code, 7, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "c"]);
        let list = list(&to);
        for (line, name) in list.iter().zip(["a", "b"]) {
            let start = format!("left out: /{name}\\xff: the target does not take this name: ");
            assert!(line.starts_with(&start), "{line}");
        }
        assert_eq!(list.len(), 2);
    }

    /// Whatever this system does with such names, it does one of two things.
    #[test]
    fn each_name_is_written_as_it_is_or_left_out_and_named() {
        let names: [&[u8]; 9] = [
            b"README",
            b"Readme",
            b"a:b",
            b"back\\slash",
            b"not\xfftext",
            "\u{e9}".as_bytes(),
            "e\u{301}".as_bytes(),
            "..\u{2215}x".as_bytes(),
            b"CON",
        ];
        let to = Scratch::new("each-name");
        let img = names
            .iter()
            .fold(TestTree::new(), |img, n| img.file_named(n, n));
        let (code, said) = exported(&img, &to);
        let there: HashMap<Vec<u8>, Vec<u8>> = std::fs::read_dir(&to.0)
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| {
                (
                    e.file_name().as_bytes().into(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        let mut left_out = 0;
        for n in names {
            let named = said.contains(&format!("left out: /{}: ", escape(n)));
            assert_eq!(
                there.get(n).map(|d| d == n),
                (!named).then_some(true),
                "{said}"
            );
            left_out += usize::from(named);
        }
        assert_eq!(code, if left_out == 0 { 0 } else { 7 }, "{said}");
        assert_eq!(
            there.len(),
            names.len() - left_out + usize::from(left_out != 0)
        );
        if cfg!(target_os = "linux") {
            assert_eq!(left_out, 0, "{said}");
        }
    }

    #[test]
    fn a_name_that_leads_elsewhere_is_left_out_and_nothing_else() {
        let to = Scratch::new("elsewhere");
        let up = Scratch::new("elsewhere-up");
        // a second entry of the same name would lead to the first one's inode
        let img = TestTree::new()
            .file_named(b".", b"1")
            .file_named(b"", b"1")
            .file_named(b"nul\0", b"1")
            .file_named(b"../elsewhere-up", b"1")
            .file_named(b"/etc", b"1")
            .dir_named(b"")
            .dir_named(b"..")
            .file("z", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcm-skipped.txt", "z"]);
        assert_eq!(list(&to).len(), 7, "{said}");
        assert!(!up.0.exists());
    }

    #[test]
    fn a_tree_deeper_than_any_path_is_written_whole() {
        const DEPTH: usize = 60;
        let to = Scratch::new("deep");
        let name = "n".repeat(200);
        let (mut img, mut path) = (TestTree::new(), String::new());
        for _ in 0..DEPTH {
            path += &name;
            img = img.dir(&path);
            path += "/";
        }
        let img = img
            .file(&format!("{path}small"), b"1")
            .file(&format!("{path}large"), &data(2 * PIECE))
            .symlink(&format!("{path}link"), b"small");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        let mut dirs = Dirs::below(&to.0).unwrap();
        let end = dirs.open(&System, path.trim_end_matches('/').as_bytes());
        let end = end.unwrap();
        for name in [&b"small"[..], b"large", b"link"] {
            assert!(System.id(end.as_fd(), name).is_ok());
        }
    }

    #[test]
    fn a_rescue_into_a_folder_that_cannot_be_written_says_what_to_do() {
        let to = Scratch::new("closed");
        let img = TestTree::new()
            .dir("d")
            .perm("d", 0o555)
            .file_bad("d/f", &data(3 * PIECE), 512, &[1])
            .file("z", b"1");
        assert_eq!(exported(&img, &to).0, 6);
        let how = How {
            all: false,
            ..RESCUE
        };
        let (code, said) = ended(|report| export(&img, &System, &[], &to.0, how, report));
        // root can write there
        if to.holds().contains(&"d/f.incomplete".to_owned()) {
            return;
        }
        assert_eq!(code, 3, "{said}");
        assert!(said.contains("allow writing to its folder, or export with --rescue --all"));
    }

    #[test]
    fn a_rescue_names_again_what_an_export_before_left_out_for_its_name() {
        const ONLY: How = How {
            all: false,
            ..RESCUE
        };
        let long = "n".repeat(256);
        let img = TestTree::new()
            .file("README", b"first")
            .file("Readme", b"second")
            .file("a", b"1")
            .file(&long, b"1");
        let to = Scratch::new("left-out-before");
        assert_eq!(exported_by(&AppleLike, &img, &to).0, 7);
        let (code, said) = ended(|report| export(&img, &AppleLike, &[], &to.0, ONLY, report));
        assert_eq!(code, 7, "{said}");
        assert!(said.contains("bcm: left out: /Readme: "), "{said}");
        assert!(
            said.contains(&format!("bcm: left out: /{long}: ")),
            "{said}"
        );
        assert!(!said.contains("nothing to rescue"), "{said}");
        assert!(said.contains("\n  2 good files left out: "), "{said}");

        let img = TestTree::new().file("a", b"1").dir("d").file("d/b", b"2");
        let to = Scratch::new("nothing-before");
        for (before, last) in [
            (
                false,
                "2 of these are not in this folder from an export before",
            ),
            (
                true,
                "2 good files left out: --rescue --all copies them too",
            ),
        ] {
            if before {
                exported(&img, &to);
            }
            let (code, said) = ended(|report| export(&img, &System, &[], &to.0, ONLY, report));
            assert_eq!(code, 0, "{said}");
            assert_eq!(
                said.contains("There is nothing to rescue."),
                before,
                "{said}"
            );
            assert!(said.trim_end().ends_with(last), "{said}");
        }
    }

    #[test]
    fn a_rescue_saves_nothing_in_a_folder_of_another_name() {
        let how = How {
            all: false,
            ..RESCUE
        };
        let img = TestTree::new()
            .dir("D")
            .file_bad("D/f", &data(PIECE), 512, &[1])
            .dir("d")
            .file_bad("d/f", &data(PIECE), 512, &[1])
            .dir("d/e")
            .file_bad("d/e/f", &data(PIECE), 512, &[1]);
        for before in [false, true] {
            let to = Scratch::new("same-folder");
            if before {
                exported_by(&AppleLike, &img, &to);
            }
            let (code, said) = ended(|report| export(&img, &AppleLike, &[], &to.0, how, report));
            assert_eq!(code, 6, "{said}");
            let mut held = to.holds();
            held.retain(|p| !p.starts_with("bcm-"));
            assert_eq!(held, ["D/", "D/f.incomplete"]);
            assert_eq!(said.matches("bcm: left out: /d: ").count(), 1, "{said}");
            assert!(!said.contains("/d/f"), "{said}");
        }
    }
}
