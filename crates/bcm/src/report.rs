// SPDX-License-Identifier: GPL-2.0
//! What a command could not give: each entry named on stderr as it is met,
//! all of them counted at the end, and which error the command ends with.

use crate::damage::{Damage, State};
use crate::doubt::Verdict;
use crate::ending::{Ending, Good};
use crate::left::LastUse;
use bcm_core::error::{Class, Error, Result};
use bcm_core::names::shorten;
use std::fmt::Display;
use std::io::Write;

/// The most lines that name an entry, of each kind: a hostile image can hold
/// any number of unreadable ones. The engine's own log is not counted: `fs/`
/// writes a line or more for each.
const MAX_NAMED: u64 = 100;

/// The bits of a superblock without a checksum may be wrong, and only copies of it that
/// differ show that.
const UNCHECKED_SUPERBLOCK: &str = "note: the superblock has no checksum, so nothing vouches \
                                    for what it says: a damaged field cannot be told from a \
                                    right one.";

/// What is no error, but to be said.
#[derive(Debug, Default)]
pub struct Notes {
    pub last_use: LastUse,
    pub unchecked_superblock: bool,
    /// Not all disks were given: the words for that.
    pub missing: Option<String>,
}

/// The most bytes kept of what an export did not copy, for its list: a
/// hostile image can have any number of long paths.
const MAX_KEPT: usize = 16 << 20;

pub struct Report<'a> {
    err: &'a mut dyn Write,
    unread: u64,
    /// Those of them that are directories, and files of which a part was kept.
    folders: u64,
    parts: u64,
    /// Files that nobody can tell to be good, and those of them that were kept.
    unverified: u64,
    unverified_parts: u64,
    /// Directories of which only that is so.
    unverified_folders: u64,
    unwritten: u64,
    /// Entries left out for their names.
    names: u64,
    /// Files past the output limit.
    too_large: u64,
    unsupported: u64,
    noted: u64,
    /// What is named, for a command that ends with a list.
    kept: Option<Kept>,
    /// How an export ended, for its last words.
    ending: Option<Ending>,
}

/// What is named, in groups: first what was lost, then the files that cannot be
/// verified, those past the output limit, and what is not supported, which is no
/// error. The first ones get
/// their room in MAX_KEPT from the later ones.
#[derive(Default)]
struct Kept {
    groups: [Group; 4],
    bytes: usize,
}

const LOST: usize = 0;
const UNVERIFIED: usize = 1;
const TOO_LARGE: usize = 2;
const UNSUPPORTED: usize = 3;

/// The first entries of a kind.
#[derive(Default)]
struct Group {
    entries: Vec<Named>,
    /// All there were, also those past MAX_KEPT.
    all: usize,
}

/// An entry of the image, and what became of it.
struct Named {
    what: &'static str,
    path: String,
    why: String,
}

impl Named {
    fn new(what: &'static str, path: &str, why: impl Display) -> Self {
        Named {
            what,
            path: path.to_owned(),
            why: why.to_string(),
        }
    }

    fn bytes(&self) -> usize {
        size_of::<Named>() + self.path.len() + self.why.len()
    }
}

impl Kept {
    fn add(&mut self, group: usize, named: Named) {
        let (first, later) = self.groups.split_at_mut(group + 1);
        for g in later.iter_mut().rev() {
            while self.bytes + named.bytes() > MAX_KEPT {
                let Some(last) = g.entries.pop() else {
                    break;
                };
                self.bytes -= last.bytes();
            }
        }
        first[group].add(named, &mut self.bytes);
    }

    /// Whether anything is named that is an error.
    fn any_lost(&self) -> bool {
        self.groups[..UNSUPPORTED].iter().any(|g| g.all != 0)
    }

    /// What is kept, in the order of the list.
    fn entries(&self) -> impl Iterator<Item = &Named> {
        self.groups.iter().flat_map(|g| &g.entries)
    }

    /// The list, a line each, after @stopped, if the export did not come to
    /// its end.
    fn text(&self, stopped: Option<&str>) -> String {
        let mut text = stopped.map_or(String::new(), |s| format!("{s}\n"));
        for e in self.entries() {
            text += &format!("{}: {}: {}\n", e.what, e.path, e.why);
        }
        let [lost, unverified, large, unsupported] = self.groups.each_ref().map(Group::left_out);
        let more = lost + unverified + large + unsupported;
        if more != 0 {
            text += &format!(
                "... and {more} more ({lost} not read or not written, {unverified} not verified, \
                 {large} too large, {unsupported} not supported): this list ends at {MAX_KEPT} bytes\n"
            );
        }
        text
    }
}

impl Group {
    /// Once one is left out all after it are: the list says where it ends.
    fn add(&mut self, named: Named, bytes: &mut usize) {
        let with = *bytes + named.bytes();
        if with <= MAX_KEPT && self.left_out() == 0 {
            *bytes = with;
            self.entries.push(named);
        }
        self.all += 1;
    }

    fn left_out(&self) -> usize {
        self.all - self.entries.len()
    }
}

impl<'a> Report<'a> {
    pub fn new(err: &'a mut dyn Write) -> Self {
        Report {
            err,
            unread: 0,
            folders: 0,
            parts: 0,
            unverified: 0,
            unverified_parts: 0,
            unverified_folders: 0,
            unwritten: 0,
            names: 0,
            too_large: 0,
            unsupported: 0,
            noted: 0,
            kept: None,
            ending: None,
        }
    }

    /// Keep what is named from here on for ended().
    pub fn keep(&mut self) {
        self.kept = Some(Kept::default());
    }

    /// @line on stderr. With stderr gone there is nobody to tell.
    pub fn say(&mut self, line: impl Display) {
        let _ = writeln!(self.err, "bcm: {line}");
    }

    /// What is known of the image before anything of it is read, for a command that can
    /// run for hours: end() says it again, with what the reads found.
    pub fn begin(&mut self, damage: Option<Damage>, notes: Notes) {
        if let Some(note) = notes.last_use.in_short() {
            self.say(format_args!("note: {note}"));
        }
        match damage {
            Some(damage) => self.say(damage),
            None => self.notes(notes),
        }
    }

    /// @path of the image cannot be read, or not whole.
    pub fn unread(&mut self, path: &str, why: impl Display) {
        self.unread += 1;
        self.name("not read", self.unread, path, why, LOST);
    }

    /// The file @path of the image is not known to be good, and what could be read
    /// of it was @kept or not.
    pub fn bad_file(&mut self, path: &str, verdict: Verdict, kept: bool, why: impl Display) {
        match verdict {
            Verdict::Damaged => {
                self.parts += u64::from(kept);
                self.unread(path, why);
            }
            Verdict::Unverified => {
                self.unverified_parts += u64::from(kept);
                self.unverified += 1;
                self.name("not verified", self.unverified, path, why, UNVERIFIED);
            }
        }
    }

    /// Not all that directory @path of the image holds may be known.
    pub fn unread_folder(&mut self, path: &str, why: impl Display) {
        self.folders += 1;
        self.unread(path, why);
    }

    /// What directory @path of the image is cannot be verified; it is made, with
    /// what is in it.
    pub fn unverified_folder(&mut self, path: &str, why: impl Display) {
        self.unverified_folders += 1;
        let nth = self.unverified_folders;
        self.name("not verified", nth, path, why, UNVERIFIED);
    }

    /// @path of the image was not written to the host, or not whole.
    pub fn unwritten(&mut self, path: &str, why: impl Display) {
        self.unwritten += 1;
        self.name("not written", self.unwritten, path, why, LOST);
    }

    /// The host cannot hold @path of the image under its name, or cannot give it whole.
    pub fn refused_name(&mut self, path: &str, why: impl Display) {
        self.names += 1;
        self.name("left out", self.names, path, why, LOST);
    }

    /// The file @path of the image is left out for its size. Whether it is damaged
    /// is not said: its size may be.
    pub fn too_large(&mut self, path: &str, why: impl Display) {
        self.too_large += 1;
        self.name("too large", self.too_large, path, why, TOO_LARGE);
    }

    /// @path of the image is of a kind that is not exported: no error.
    pub fn unsupported(&mut self, path: &str, why: impl Display) {
        self.unsupported += 1;
        self.name("not supported", self.unsupported, path, why, UNSUPPORTED);
    }

    /// The file @path of the image was read whole, but @why it does not fit together:
    /// no error.
    pub fn noted(&mut self, path: &str, why: impl Display) {
        let so_far = "all of it could be read, and nothing else is known to be wrong";
        self.note(path, why, so_far);
    }

    /// As noted(), of a file that is about to be read.
    pub fn noted_unread(&mut self, path: &str, why: impl Display) {
        let so_far = "nothing else is known to be wrong with it so far";
        self.note(path, why, so_far);
    }

    fn note(&mut self, path: &str, why: impl Display, so_far: &str) {
        self.noted += 1;
        let why = format!("{why}; {so_far}");
        self.first_ones(self.noted, &Named::new("note", path, why));
    }

    fn name(&mut self, what: &'static str, nth: u64, path: &str, why: impl Display, group: usize) {
        let named = Named::new(what, path, why);
        self.first_ones(nth, &named);
        if let Some(kept) = &mut self.kept {
            kept.add(group, named);
        }
    }

    /// @named, the @nth of its kind, said if it is one of the first.
    fn first_ones(&mut self, nth: u64, named: &Named) {
        if nth <= MAX_NAMED {
            self.say_named(named);
        } else if nth == MAX_NAMED + 1 {
            let what = named.what;
            self.say(format_args!("{what}: more, only counted from here on"));
        }
    }

    fn say_named(&mut self, e: &Named) {
        let path = shorten(e.path.clone());
        self.say(format_args!("{}: {path}: {}", e.what, e.why));
    }

    /// An export came to its end, or to the path @stopped, with these @good files.
    /// If something was lost, all that was named since keep() goes to a list,
    /// which @write_list makes of its text; it gives the list's name.
    pub fn ended(
        &mut self,
        good: Good,
        rescue: bool,
        stopped: Option<String>,
        write_list: impl FnOnce(&str) -> Result<String>,
    ) {
        let kept = self.kept.take().unwrap_or_default();
        let list = (kept.any_lost()).then(|| {
            let stop = stopped.as_ref().map(|path| {
                format!(
                    "The export stopped at {path}: what comes after it is not listed; \
                     links come last."
                )
            });
            write_list(&kept.text(stop.as_deref())).map_err(|e| e.msg)
        });
        self.ending = Some(Ending {
            good,
            unsupported: self.unsupported,
            too_large: self.too_large,
            unverified: self.unverified,
            unverified_parts: self.unverified_parts,
            unverified_folders: self.unverified_folders,
            damaged: self.unread - self.folders,
            parts: self.parts,
            folders: self.folders,
            unwritten: self.unwritten,
            names: self.names,
            list,
            stopped: stopped.map(shorten),
            older: false,
            last_use: None,
            nothing: false,
            rescue,
        });
    }

    /// An export came to nothing: what it was to copy could not be read, or not found.
    /// Of the latter end() says so only if the damage can be why.
    pub fn nothing_copied(&mut self) {
        self.ending = Some(Ending {
            nothing: true,
            ..Ending::default()
        });
    }

    /// Whether something of the image could not be read, or not be trusted.
    pub fn any_unread(&self) -> bool {
        self.unread != 0
            || self.unverified != 0
            || self.unverified_folders != 0
            || self.too_large != 0
    }

    /// What reading @path gave; an entry the image does not give is noted, for
    /// the command to go on with the next one. Any other error ends it.
    pub fn past_unread(&mut self, path: &str, r: Result<()>, folder: bool) -> Result<()> {
        match r {
            Err(e) if e.class == Class::Read => {
                self.folders += u64::from(folder);
                match self.kept {
                    Some(_) => self.unread(path, format_args!("unreadable: {e}")),
                    None => self.unread(path, e),
                }
                Ok(())
            }
            r => r,
        }
    }

    /// What there is to say of an image that is not known to be damaged.
    fn notes(&mut self, notes: Notes) {
        if notes.unchecked_superblock {
            self.say(UNCHECKED_SUPERBLOCK);
        }
        if let Some(missing) = notes.missing {
            self.say(missing);
        }
    }

    /// The end of a command that came to @done on an image with @damage, or else
    /// with @notes. All there is to say is said,
    /// but for the last, which is its error; its class is that of @done, else
    /// of what was not written, else of what was not read, else of a name. But a name
    /// that was not found is one not read, if the damage can be why.
    pub fn end(&mut self, done: Result<()>, damage: Option<Damage>, notes: Notes) -> Result<()> {
        let hidden = damage.as_ref().and_then(Damage::hides_names);
        let done = done.map_err(|e| match hidden {
            Some(why) if e.class == Class::NotFound => {
                Error::new(Class::Read, format!("{}: {why}", e.msg))
            }
            _ => e,
        });
        if done.as_ref().is_err_and(|e| e.class == Class::NotFound) {
            self.ending = None;
        }
        let whole = damage.is_none() && !self.any_unread();
        if let Some(note) = notes.last_use.note(whole) {
            self.say(note);
        }
        let last_use = notes.last_use;
        if damage.is_none() {
            self.notes(notes);
        }
        let class = match &done {
            Err(e) => Some(e.class),
            Ok(()) if self.unwritten != 0 => Some(Class::HostIo),
            Ok(()) if self.any_unread() || damage.is_some() => Some(Class::Read),
            Ok(()) if self.names != 0 => Some(Class::Name),
            Ok(()) => None,
        };
        let state = damage.as_ref().map_or(State::Healthy, Damage::state);
        let older = damage.as_ref().is_some_and(Damage::older);
        let damage = damage.map(|d| d.to_string());
        let mut words = Vec::new();
        if let Some(mut ending) = self.ending.take() {
            ending.older = older;
            ending.last_use = last_use.in_short();
            // the end of an export says itself that a disk is missing
            if !matches!(state, State::DiskMissing(..)) {
                words.extend(damage);
            }
            let why = done.err().map_or(String::new(), |e| e.msg);
            words.push(ending.text(state, &why));
        } else {
            if self.unread != 0 {
                words.push(format!(
                    "not read, in all: {}. What is in an unreadable directory is not counted.",
                    self.unread
                ));
            }
            if self.names != 0 {
                words.push(format!("left out, in all: {}", self.names));
            }
            if self.unverified != 0 {
                words.push(format!(
                    "listed, but not verified, in all: {}. Size, mode and time may be wrong.",
                    self.unverified
                ));
            }
            words.extend(damage);
            words.extend(done.err().map(|e| e.msg));
        }
        let last = match class {
            Some(_) => words.pop(),
            None => None,
        };
        for w in words {
            self.say(w);
        }
        class.map_or(Ok(()), |c| Err(Error::new(c, last.unwrap_or_default())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::left::Left;

    fn end(done: Result<()>, damage: bool, unread: bool) -> (Result<()>, String) {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        if unread {
            report.unread("/f", "EIO");
        }
        let r = report.end(
            done,
            damage.then(|| Damage::of_btrees(&["snapshots"])),
            Notes::default(),
        );
        (r, String::from_utf8_lossy(&err).into_owned())
    }

    #[test]
    fn a_long_command_says_what_is_known_before_it_begins() {
        let begin = |damage, left| {
            let mut err = Vec::new();
            let notes = Notes {
                last_use: LastUse::new(left, 0, 0),
                ..Notes::default()
            };
            Report::new(&mut err).begin(damage, notes);
            String::from_utf8(err).unwrap()
        };
        assert_eq!(begin(None, Left::ShutDown), "");
        let said = begin(None, Left::CutOff);
        assert!(said.starts_with("bcm: note: This disk was not removed safely"));
        let said = begin(Some(Damage::of_btrees(&["snapshots"])), Left::ShutDown);
        assert!(said.starts_with("bcm: the image is damaged"), "{said}");
    }

    #[test]
    fn a_damaged_image_never_ends_well() {
        assert_eq!(end(Ok(()), false, false), (Ok(()), String::new()));
        let (r, said) = end(Ok(()), true, false);
        let e = r.unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert!(e.msg.ends_with("(Damaged: btrees: snapshots)"), "{}", e.msg);
        assert!(said.is_empty(), "run() says the error");

        let missing = || Error::new(Class::NotFound, "/a: no such file or directory");
        let (r, said) = end(Err(missing()), true, false);
        let e = r.unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert_eq!(
            e.msg,
            "/a: no such file or directory: the damage may be why"
        );
        assert!(said.starts_with("bcm: the image is damaged"));
    }

    #[test]
    fn a_name_not_found_is_an_error_of_the_image_only_if_that_can_be_why() {
        let missing = || Error::new(Class::NotFound, "/a: no such file or directory");
        for damage in [None, Some(Damage::of_btrees(&["extents"]))] {
            let mut err = Vec::new();
            let r = Report::new(&mut err).end(Err(missing()), damage, Notes::default());
            assert_eq!(r, Err(missing()));
        }
        let other = Error::new(Class::HostIo, "standard output: full");
        let (r, _) = end(Err(other), true, false);
        assert_eq!(r.unwrap_err().class, Class::HostIo);
    }

    #[test]
    fn an_export_of_a_name_that_damage_can_hide_has_last_words() {
        let missing = || Error::new(Class::NotFound, "/a: no such file or directory");
        let end = |damage| {
            let mut err = Vec::new();
            let mut report = Report::new(&mut err);
            report.nothing_copied();
            report.end(Err(missing()), damage, Notes::default())
        };
        assert_eq!(end(None), Err(missing()));
        assert_eq!(end(Some(Damage::of_btrees(&["extents"]))), Err(missing()));
        let e = end(Some(Damage::of_btrees(&["dirents"]))).unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert_eq!(
            e.msg,
            "Export finished, but nothing was copied: /a: no such file or directory: \
             the damage may be why"
        );
    }

    #[test]
    fn a_superblock_without_a_checksum_is_a_note() {
        let notes = Notes {
            unchecked_superblock: true,
            ..Notes::default()
        };
        let mut err = Vec::new();
        assert_eq!(Report::new(&mut err).end(Ok(()), None, notes), Ok(()));
        let said = String::from_utf8(err).unwrap();
        assert!(said.starts_with("bcm: note: the superblock has no checksum, so nothing vouches "));
        assert_eq!(said.lines().count(), 1, "{said}");
    }

    const GOOD: Good = Good {
        copied: 3,
        links: 0,
        unchecked: 0,
        noted: 0,
        left_out: 0,
        absent: 0,
    };

    /// An export's list, and all it said, that met what @met notes.
    fn listed(met: impl FnOnce(&mut Report<'_>)) -> (String, String) {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        met(&mut report);
        let mut text = String::new();
        report.ended(GOOD, false, None, |t| {
            text = t.into();
            Ok("list".into())
        });
        report.end(Ok(()), None, Notes::default()).unwrap_err();
        (text, String::from_utf8(err).unwrap())
    }

    #[test]
    fn r3_an_export_s_own_words_come_last_whichever_code_wins() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        report.unwritten("/f", "refused");
        report.ended(GOOD, false, None, |_| Ok("list".into()));
        let e = report
            .end(
                Ok(()),
                Some(Damage::of_btrees(&["inodes"])),
                Notes::default(),
            )
            .unwrap_err();
        assert_eq!(e.class, Class::HostIo);
        assert_eq!(
            e.msg,
            "Export finished, but the image is damaged.\n  3 files copied\n  \
             1 problem with writing to the target\n  (list: list)"
        );
        let said = String::from_utf8(err).unwrap();
        assert!(said.ends_with("(Damaged: btrees: inodes)\n"));
    }

    #[test]
    fn a_list_past_its_size_says_where_it_ends() {
        let path = format!("/{}", "p".repeat(MAX_KEPT / 200));
        let (text, said) = listed(|report| (0..300).for_each(|_| report.unread(&path, "EIO")));
        let listed = text.lines().count() - 1;
        assert!((190..200).contains(&listed), "{listed}");
        assert!(text.len() <= MAX_KEPT + 100);
        let last = format!(
            "... and {0} more ({0} not read or not written, 0 not verified, 0 too large, 0 not \
             supported): \
             this list ends at 16777216 bytes",
            300 - listed
        );
        assert_eq!(text.lines().last(), Some(last.as_str()));
        assert!(said.len() < 150 * 1200, "{}", said.len());
    }

    #[test]
    fn what_is_not_supported_takes_no_place_in_the_list_from_what_was_lost() {
        let path = |of: &str| format!("/{of}{}", "p".repeat(MAX_KEPT / 200));
        let (text, _) = listed(|report| {
            for _ in 0..300 {
                report.unsupported(&path("link"), "a symlink");
            }
            for _ in 0..50 {
                report.unread(&path("lost"), "EIO");
                report.unwritten(&path("lost"), "refused");
            }
            report.unsupported("/short", "a symlink");
        });
        let kinds: Vec<_> = text
            .lines()
            .map(|l| l.split(": ").next().unwrap())
            .collect();
        let lost = ["not read", "not written"].repeat(50);
        assert_eq!(kinds[..100], lost);
        let links = kinds.len() - 101;
        assert!((90..100).contains(&links), "{links}");
        assert!(
            kinds[100..100 + links]
                .iter()
                .all(|k| *k == "not supported")
        );
        assert!(text.len() <= MAX_KEPT + 200);
        let last = format!(
            "... and {0} more (0 not read or not written, 0 not verified, 0 too large, {0} not \
             supported): \
             this list ends at 16777216 bytes",
            301 - links
        );
        assert_eq!(text.lines().last(), Some(last.as_str()));
    }

    #[test]
    fn r3_damaged_files_come_first_in_the_list_and_are_counted_apart() {
        let (text, said) = listed(|report| {
            for _ in 0..150 {
                report.bad_file("/fine", Verdict::Unverified, false, "extents");
            }
            report.bad_file("/bad", Verdict::Damaged, false, "EIO");
        });
        assert_eq!(text.lines().next(), Some("not read: /bad: EIO"));
        assert_eq!(
            text.lines()
                .filter(|l| *l == "not verified: /fine: extents")
                .count(),
            150
        );
        assert_eq!(said.matches("not verified: /fine").count(), 100);
        assert!(said.contains("bcm: not read: /bad: EIO\n"));

        // and get their room from the others
        let path = |of: &str| format!("/{of}{}", "p".repeat(MAX_KEPT / 200));
        let (text, _) = listed(|report| {
            for _ in 0..300 {
                report.bad_file(&path("fine"), Verdict::Unverified, false, "extents");
            }
            report.unread(&path("lost"), "EIO");
        });
        assert!(text.starts_with("not read: /lost"));
        assert!(text.len() <= MAX_KEPT + 200);
    }

    #[test]
    fn what_was_not_read_is_counted_before_the_damage_is_said() {
        let (r, said) = end(Ok(()), true, true);
        assert!(r.unwrap_err().msg.starts_with("the image is damaged"));
        assert!(said.starts_with("bcm: not read: /f: EIO\nbcm: not read, in all: 1."));
        assert_eq!(said.lines().count(), 2);
    }

    #[test]
    fn an_export_without_a_disk_says_so_once_and_not_that_files_are_damaged() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        report.bad_file("/f", Verdict::Damaged, false, "EIO");
        report.ended(GOOD, false, None, |_| Ok("bcm-skipped.txt".into()));
        let e = report
            .end(
                Ok(()),
                Some(Damage::of_a_missing_device()),
                Notes::default(),
            )
            .unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert_eq!(e.msg.matches("missing").count(), 1, "{}", e.msg);
        assert!(!e.msg.contains("damaged") && !e.msg.contains("--rescue"));
        assert_eq!(String::from_utf8(err).unwrap(), "bcm: not read: /f: EIO\n");
    }

    #[test]
    fn a_missing_disk_is_said_without_any_other_error() {
        for damaged in [false, true] {
            let mut err = Vec::new();
            let damage = damaged.then(Damage::of_a_missing_device);
            let notes = Notes {
                missing: Some("note: one is missing".into()),
                ..Notes::default()
            };
            let r = Report::new(&mut err).end(Ok(()), damage, notes);
            assert_eq!(r.is_err(), damaged);
            let said = String::from_utf8(err).unwrap();
            // the error says it too
            let want = if damaged {
                ""
            } else {
                "bcm: note: one is missing\n"
            };
            assert_eq!(said, want);
        }
    }

    #[test]
    fn a_disk_not_removed_safely_is_a_note_and_said_at_the_end_of_an_export() {
        const NOTE: &str = "bcm: note: This disk was not removed safely.";
        for (damaged, left, noted) in [
            (false, Left::CutOff, true),
            (false, Left::ShutDown, false),
            (true, Left::CutOff, true),
        ] {
            let mut err = Vec::new();
            let damage = damaged.then(|| Damage::of_btrees(&["inodes"]));
            let notes = Notes {
                last_use: LastUse::new(left, 0, 0),
                ..Notes::default()
            };
            let r = Report::new(&mut err).end(Ok(()), damage, notes);
            assert_eq!(r.is_ok(), !damaged);
            let said = String::from_utf8(err).unwrap();
            assert_eq!(said.starts_with(NOTE), noted, "{said}");
            assert_eq!(said.lines().count(), usize::from(noted), "{said}");
            assert_eq!(said.contains("not affected"), noted && !damaged, "{said}");
        }

        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        report.ended(Good::default(), false, None, |_| Ok("list".into()));
        let notes = Notes {
            last_use: LastUse::new(Left::CutOff, 0, 0),
            ..Notes::default()
        };
        assert_eq!(report.end(Ok(()), None, notes), Ok(()));
        let said = String::from_utf8(err).unwrap();
        assert!(said.starts_with(NOTE), "{said}");
        let last = "\nbcm: Export finished. 0 files copied.\n  This disk was not removed \
                    safely: newer or changed files may be missing\n";
        assert!(said.ends_with(last), "{said}");
    }

    #[test]
    fn r1_an_older_state_never_ends_well() {
        const OLDER: &str = "this is an older state of the image";
        let mut err = Vec::new();
        let damage = || Some(Damage::of_an_older_state());
        let r = Report::new(&mut err).end(Ok(()), damage(), Notes::default());
        let e = r.unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert!(e.msg.starts_with(OLDER), "{}", e.msg);

        // the last words of an export say it too, whatever it copied
        for rescue in [false, true] {
            let mut err = Vec::new();
            let mut report = Report::new(&mut err);
            report.keep();
            report.ended(Good::default(), rescue, None, |_| Ok("list".into()));
            let r = report.end(Ok(()), damage(), Notes::default());
            let e = r.unwrap_err();
            assert_eq!(e.class, Class::Read);
            assert_eq!(
                e.msg,
                format!(
                    "Export finished, but {OLDER}: newer files or changes can be missing.\n  \
                     0 files copied"
                )
            );
            let said = String::from_utf8(err).unwrap();
            assert!(said.starts_with(&format!("bcm: {OLDER}: ")), "{said}");
        }
    }

    #[test]
    fn only_what_the_image_does_not_give_is_gone_past() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        let full = || Err(Error::new(Class::HostIo, "standard output: full"));
        assert_eq!(report.past_unread("/f", full(), false), full());
        assert_eq!(report.end(Ok(()), None, Notes::default()), Ok(()));
        assert!(err.is_empty());
    }
}
