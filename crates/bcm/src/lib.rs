// SPDX-License-Identifier: GPL-2.0
//! bcm, the macosbcachefs image reader: `show-super`, `list`, `cat`, `export`,
//! `subvolumes` and `mount` on a bcachefs image file, read-only, through bcachefs's own
//! `fs/`. Every failure is an error with a stable exit code
//! (`bcm_core::error::Class`), never a panic of ours.

pub mod damage;
mod doubt;
mod ending;
pub mod engine;
mod export;
mod host;
mod journal;
mod left;
mod lost;
mod mount;
mod nfs;
mod origin;
mod out;
mod plan;
mod report;
mod rescue;
pub mod stderr;
#[cfg(test)]
mod test_tree;
mod trust;
mod unlock;
mod walk;

use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcm_core::cli::{self, Command, Source};
use bcm_core::error::{Class, Error, Result};
use bcm_core::listing::{Entry, Kind, Subvol};
use engine::Image;
use export::{How, export};
use host::System;
use mount::Mount;
use report::Report;
use std::ffi::OsString;
use std::io::Write;
use walk::{Tree, below, kind, leaf, mode, name_unreached, of, other_kind, resolve, shown, walk};

const UPSTREAM: &str = include_str!("../../../UPSTREAM");

fn upstream_short() -> &'static str {
    UPSTREAM
        .lines()
        .find_map(|l| l.strip_prefix("short="))
        .unwrap_or("unknown")
}

fn host(what: impl std::fmt::Display, e: &std::io::Error) -> Error {
    Error::new(Class::HostIo, format!("{what}: {e}"))
}

fn write_out(out: &mut dyn Write, bytes: &[u8]) -> Result<()> {
    out.write_all(bytes)
        .map_err(|e| host("standard output", &e))
}

/// Runs @args (without the program name); the exit code.
pub fn run(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let r = cli::parse(args).and_then(|c| dispatch(c, out, err));
    let flushed = out.flush();
    let r = r.and_then(|()| flushed.map_err(|e| host("standard output", &e)));
    exit_code(r, err)
}

/// The exit code of a command that came to @r, its error said.
fn exit_code(r: Result<()>, err: &mut dyn Write) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            Report::new(err).say(&e);
            e.class.exit_code()
        }
    }
}

fn dispatch(c: Command, out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    match c {
        Command::Help => write_out(out, format!("{}\n", cli::USAGE).as_bytes()),
        Command::Version => write_out(
            out,
            format!(
                "bcm {} (macosbcachefs {}, bcachefs-tools {} with the macosbcachefs patches)\n",
                env!("CARGO_PKG_VERSION"),
                option_env!("BCM_COMMIT").unwrap_or("commit unknown"),
                upstream_short()
            )
            .as_bytes(),
        ),
        Command::ShowSuper { source } => {
            let img = Image::open_super(&source)?;
            write_out(out, img.super_text()?.as_bytes())?;
            Report::new(err).end(Ok(()), img.superblock_damage(), img.notes())
        }
        Command::List {
            source,
            path,
            recursive,
        } => reading(&source, err, |img, report| {
            list(img, &path, recursive, out, report)
        }),
        Command::Cat {
            source,
            path,
            max_output,
        } => reading(&source, err, |img, report| {
            cat(img, &path, max_output, out, report)
        }),
        Command::Export {
            source,
            dir,
            path,
            max_output,
            rescue,
            all,
        } => reading(&source, err, |img, report| {
            let how = How {
                max_output,
                rescue,
                all,
            };
            export(img, &System, &path, &dir, how, report)
        }),
        Command::Subvolumes { source } => reading(&source, err, |img, report| {
            let (found, read) = img.subvolumes();
            subvolumes(found, out, report)?;
            read
        }),
        Command::Mount { source, folder } => {
            let mount = Mount::new(folder)?;
            reading(&source, err, |img, report| {
                report.begin(img.damage(false), img.notes());
                mount.serve(img, out, report)
            })
        }
    }
}

/// @command on @source's filesystem. If part of it could not be read, or
/// `fs/` lost data on the way, it fails, whatever the command could give.
fn reading(
    source: &Source,
    err: &mut dyn Write,
    command: impl FnOnce(&Image, &mut Report<'_>) -> Result<()>,
) -> Result<()> {
    let img = Image::open(source)?;
    let mut report = Report::new(err);
    let done = command(&img, &mut report);
    let unread = report.any_unread() || done.as_ref().is_err_and(|e| e.class == Class::Read);
    report.end(done, img.damage(unread), img.notes())
}

fn entry(img: &dyn Tree, path: Vec<u8>, inum: SubvolInum, bi: &InodeUnpacked) -> Result<Entry> {
    let kind = kind(bi)?;
    if let Some(doubt) = img.cut_off(inum).damage {
        return Err(Error::new(Class::Read, doubt.why));
    }
    let (mtime_sec, mtime_nsec) = img.time(bi.bi_mtime);
    let target = match kind {
        Kind::Symlink => Some(img.readlink(inum, bi)?),
        _ => None,
    };
    Ok(Entry {
        path,
        kind,
        perm: mode(bi) & 0o7777,
        size: bi.bi_size,
        mtime_sec,
        mtime_nsec,
        target,
    })
}

/// A line for each subvolume that was @found; one that cannot be told is noted.
fn subvolumes(
    found: Vec<(u64, Result<Subvol>)>,
    out: &mut dyn Write,
    report: &mut Report<'_>,
) -> Result<()> {
    for (id, subvol) in found {
        match subvol {
            Ok(s) => {
                write_out(out, format!("{}\n", s.line()).as_bytes())?;
                if s.is_unreached() {
                    let why = "no folder leads to it, so what is in it is in no list and no export";
                    report.unread(&format!("subvolume {id}"), why);
                }
            }
            Err(e) => report.unread(&format!("subvolume {id}"), e),
        }
    }
    Ok(())
}

/// An error if nobody can tell whether a change of the file @inum was cut off: its
/// line may be wrong, and is given all the same.
fn whole(img: &dyn Tree, inum: SubvolInum, bi: &InodeUnpacked) -> Result<()> {
    match kind(bi)? {
        Kind::File => img.cut_off(inum).refused(),
        _ => Ok(()),
    }
}

fn list(
    img: &dyn Tree,
    path: &[Vec<u8>],
    recursive: bool,
    out: &mut dyn Write,
    report: &mut Report<'_>,
) -> Result<()> {
    let (inum, bi) = resolve(img, path)?;
    if kind(&bi).map_err(|e| of(path, e))? != Kind::Dir {
        let line = entry(img, leaf(path).to_vec(), inum, &bi);
        let line = line.map_err(|e| of(path, e))?.line();
        write_out(out, format!("{line}\n").as_bytes())?;
        let sure = whole(img, inum, &bi).and_then(|()| img.inode_evidence(inum).refused());
        return sure.map_err(|e| of(path, e));
    }
    if recursive && path.is_empty() {
        name_unreached(img, report);
    }
    walk(img, path, (inum, bi), recursive, report, &mut |e| {
        e.entry.refused()?;
        let line = entry(img, e.path.clone(), e.inum, &e.inode)?.line();
        write_out(out, format!("{line}\n").as_bytes())?;
        whole(img, e.inum, &e.inode)?;
        Ok(img.inode_evidence(e.inum))
    })
}

/// What to do about what a limit refuses, @sizes of an image that is @damaged or
/// not: past the limit a wrong size would only fill the disk with zeroes.
fn advice(damaged: bool, sizes: &str) -> String {
    match damaged {
        true => format!(
            "the image is damaged or not all of it was given, so {sizes}, use a larger \
             --max-output BYTES, or --no-limit"
        ),
        false => "raise it with --max-output BYTES, or --no-limit".into(),
    }
}

/// Refuses @bytes of output past @max, before anything is written.
fn within_limit(what: &str, bytes: u64, max: u64, advice: &str) -> Result<()> {
    if bytes <= max {
        return Ok(());
    }
    Err(Error::new(
        Class::TooBig,
        format!(
            "{what}: {bytes} bytes (holes included), more than the output limit of {max}; \
             nothing was written ({advice})"
        ),
    ))
}

fn cat(
    img: &dyn Tree,
    path: &[Vec<u8>],
    max_output: u64,
    out: &mut dyn Write,
    report: &mut Report<'_>,
) -> Result<()> {
    let (inum, bi) = resolve(img, path)?;
    match kind(&bi).map_err(|e| of(path, e))? {
        Kind::File => {
            let advice = advice(img.damaged(), "this size may be wrong; if it looks right");
            within_limit(&shown(path), bi.bi_size, max_output, &advice)?;
            img.read_file((inum, &bi), &mut |d| write_out(out, d))?;
            let evidence = img.evidence((inum, &bi));
            evidence.refused().map_err(|e| of(path, e))?;
            if let Some(why) = evidence.noted {
                report.noted(&below(path, b""), why);
            }
            Ok(())
        }
        k => {
            let no = format!("not a regular file (type {})", k.letter());
            Err(other_kind(img, path, inum, &no))
        }
    }
}

/// A command of a test: its exit code, and what it said.
#[cfg(test)]
fn ended(command: impl FnOnce(&mut Report<'_>) -> Result<()>) -> (i32, String) {
    use report::Notes;
    let mut err = Vec::new();
    let mut report = Report::new(&mut err);
    let done = command(&mut report);
    let done = report.end(done, None, Notes::default());
    let code = exit_code(done, &mut err);
    (code, String::from_utf8_lossy(&err).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_tree::TestTree;

    /// cat() of @path of @img to @out, what it notes left out.
    fn cat_to(
        img: &TestTree,
        path: &[Vec<u8>],
        max_output: u64,
        out: &mut dyn Write,
    ) -> Result<()> {
        cat(
            img,
            path,
            max_output,
            out,
            &mut Report::new(&mut Vec::new()),
        )
    }

    /// @img listed whole: the exit code, stdout's last columns, and stderr.
    fn listed(img: &TestTree) -> (i32, Vec<String>, String) {
        let mut out = Vec::new();
        let (code, said) = ended(|report| list(img, &[], true, &mut out, report));
        let out = String::from_utf8(out).unwrap();
        let paths = out.lines().map(|l| l.splitn(5, ' ').last().unwrap().into());
        (code, paths.collect(), said)
    }

    #[test]
    fn a_listing_goes_on_past_what_cannot_be_read() {
        let img = TestTree::new()
            .no_inode("a")
            .dir("bad")
            .file("bad/early", b"1")
            .cut_dir("bad")
            .dir("d")
            .bad_symlink("d/l")
            .file_cut("d/m", b"only its data is unreadable", 0)
            .file("z", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["bad", "d", "z", "bad/early", "d/m"]);
        let named: Vec<_> = said.lines().collect();
        assert_eq!(named.len(), 4, "{said}");
        assert!(named[0].starts_with("bcm: not read: /a: inode 1:"));
        assert_eq!(named[1], "bcm: not read: /bad: reading a directory: EIO");
        assert_eq!(named[2], "bcm: not read: /d/l: reading file data: EIO");
        assert!(named[3].starts_with("bcm: not read, in all: 3."));
    }

    #[test]
    fn a_listing_ends_at_the_limit_of_its_memory() {
        let mut img = TestTree::new();
        for n in 0..50 {
            img = img.dir(&format!("d{n:02}"));
        }
        let (code, paths, said) = listed(&img.memory(4 << 20));
        assert_eq!((code, paths.len()), (0, 50), "{said}");
        let mut img = TestTree::new();
        for n in 0..50 {
            img = img.dir(&format!("d{n:02}"));
        }
        let (code, _, said) = listed(&img.memory(4000));
        assert_eq!(code, 8, "{said}");
        assert!(said.contains("more files and folders than bcm holds in memory"));
    }

    #[test]
    fn a_directory_reached_twice_is_not_entered_again() {
        let img = TestTree::new()
            .dir("d")
            .loop_to("d/back", "d")
            .loop_to("d/top", "")
            .file("z", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["d", "z", "d/back", "d/top"]);
        assert!(
            said.contains(
                "bcm: not read: /d/back: a directory reached twice: the image is damaged\n"
            )
        );
        assert!(said.contains("bcm: not read, in all: 2."));
    }

    #[test]
    fn an_entry_that_its_inode_does_not_know_is_not_listed_as_right() {
        let img = TestTree::new()
            .dir("a")
            .dir("a/b")
            .file("a/b/f", b"1")
            .file("g", b"1")
            .loop_to("again", "a/b")
            .loop_to("h", "g")
            .wrong_entry("again")
            .wrong_entry("h");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["a", "g", "a/b", "a/b/f"]);
        assert!(said.contains("bcm: not read: /again: its inode names another place"));
        assert!(said.contains("bcm: not read: /h: its inode names another place"));

        let path = |p: &str| p.split('/').map(|c| c.into()).collect::<Vec<Vec<u8>>>();
        let cat = |p| cat_to(&img, &path(p), 9, &mut Vec::new());
        assert_eq!(cat("a/b/f"), Ok(()));
        // also what is below it, or is not there
        for wrong in ["h", "again/f", "again/none", "h/none"] {
            let e = cat(wrong).unwrap_err();
            assert_eq!(e.class, Class::Read, "{wrong}: {}", e.msg);
        }
        let list = |p| ended(|report| list(&img, &path(p), false, &mut Vec::new(), report));
        assert_eq!((list("a/b").0, list("again").0, list("h").0), (0, 6, 6));
    }

    #[test]
    fn what_its_directory_calls_something_else_is_neither_listed_nor_read_as_right() {
        let img = TestTree::new()
            .dir("d")
            .listed_as("d", Kind::File)
            .file("d/f", b"1")
            .file("f", b"1")
            .listed_as("f", Kind::Symlink)
            .file("g", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths), (6, vec!["g".to_owned()]), "{said}");
        assert!(said.contains("bcm: not read: /f: its directory and its inode disagree"));
        for path in [&[b"f".to_vec()][..], &[b"d".to_vec(), b"f".to_vec()]] {
            let mut out = Vec::new();
            let e = cat_to(&img, path, 9, &mut out).unwrap_err();
            assert_eq!((e.class, out.len()), (Class::Read, 0), "{}", e.msg);
        }
    }

    #[test]
    fn a_file_whose_change_was_cut_off_is_neither_listed_nor_read_as_right() {
        let img = TestTree::new()
            .file("f", b"12")
            .file("g", b"1")
            .cut_off_file("f");
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths), (6, vec!["g".to_owned()]), "{said}");
        assert!(said.contains("bcm: not read: /f: a change of its length was cut off"));

        let mut out = Vec::new();
        let e = cat_to(&img, &[b"f".to_vec()], 9, &mut out).unwrap_err();
        assert_eq!((e.class, &out[..]), (Class::Read, &b"12"[..]));
        assert_eq!(cat_to(&img, &[b"g".to_vec()], 9, &mut out), Ok(()));
    }

    #[test]
    fn a_file_that_was_being_cut_is_listed_and_read_as_the_shorter_one() {
        let img = TestTree::new().file("f", b"12345").being_cut("f", 2);
        let mut out = Vec::new();
        let (code, said) = ended(|report| list(&img, &[], true, &mut out, report));
        assert_eq!((code, &*said), (0, ""));
        assert_eq!(out, b"f 0644 2 1.000000000 f\n");
        out.clear();
        assert_eq!(cat_to(&img, &[b"f".to_vec()], 2, &mut out), Ok(()));
        assert_eq!(out, b"12");
    }

    #[test]
    fn a_file_that_nobody_can_verify_is_given_with_an_error() {
        let index = "the index that leads to it is damaged, or not all of it could be read";
        let img = TestTree::new().file("f", b"12").dir("d");
        let img = img.cut_offs_unread();
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths), (6, vec!["d".into(), "f".into()]));
        assert!(said.starts_with(&format!("bcm: not read: /f: {index} (logged_ops)\n")));
        assert!(said.contains("bcm: not read, in all: 1."), "{said}");

        let f = [b"f".to_vec()];
        let mut out = Vec::new();
        let (code, said) = ended(|report| list(&img, &f, false, &mut out, report));
        assert_eq!(code, 6, "{said}");
        assert!(out.ends_with(b"f\n"));

        let unverified = TestTree::new().file("f", b"12").unverified("f");
        for (img, what) in [(&img, "logged_ops"), (&unverified, "inodes")] {
            let mut out = Vec::new();
            let e = cat_to(img, &f, 9, &mut out).unwrap_err();
            assert_eq!((e.class, &out[..]), (Class::Read, &b"12"[..]));
            assert_eq!(e.msg, format!("/f: {index} ({what})"));
        }
    }

    #[test]
    fn a_wrong_kind_is_damage_only_if_nobody_can_verify_the_inode() {
        let d = [b"d".to_vec()];
        let img = || TestTree::new().dir("d").damaged();
        for (img, class) in [
            (img(), Class::Usage),
            (img().unverified_by("d", "extents"), Class::Usage),
            (img().unverified("d"), Class::Read),
            (img().unverified_by("d", doubt::ALL), Class::Read),
        ] {
            let e = cat_to(&img, &d, 9, &mut Vec::new()).unwrap_err();
            assert_eq!(e.class, class, "{e}");
            assert!(e.msg.starts_with("/d: not a regular file (type d)"), "{e}");
        }
    }

    #[test]
    fn an_entry_whose_inode_nobody_can_verify_is_listed_and_named() {
        let img = TestTree::new()
            .dir("d")
            .unverified("d")
            .file("d/f", b"1")
            .unverified_by("d/f", doubt::ALL)
            .file("data", b"1")
            .unverified_by("data", "extents")
            .file("good", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["d", "data", "good", "d/f"]);
        let why = "the index that leads to it is damaged, or not all of it could be read";
        let want = [
            format!("bcm: not verified: /d: {why} (inodes)"),
            format!("bcm: not verified: /d/f: {why} (all of it)"),
            "bcm: listed, but not verified, in all: 2. Size, mode and time may be wrong.".into(),
        ];
        assert_eq!(said.lines().collect::<Vec<_>>(), want);

        let path = [b"d".to_vec(), b"f".to_vec()];
        let mut out = Vec::new();
        let (code, said) = ended(|report| list(&img, &path, false, &mut out, report));
        assert_eq!(code, 6, "{said}");
        assert!(out.ends_with(b"f\n"));
        assert_eq!(said, format!("bcm: /d/f: {why} (all of it)\n"));
    }

    #[test]
    fn a_subvolume_that_cannot_be_told_is_named_and_the_others_listed() {
        let good = |id: u32, path: &str| {
            let s = Subvol {
                id,
                ro: false,
                snapshot: false,
                state: bcm_core::listing::SubvolState::Live,
                creation_parent: 0,
                fs_path_parent: 0,
                path: path.into(),
            };
            (u64::from(id), Ok(s))
        };
        let bad = Err(Error::new(Class::Read, "its path: EIO"));
        let found = vec![good(1, "/"), (7, bad), good(8, "/s")];
        let mut out = Vec::new();
        let (code, said) = ended(|report| subvolumes(found, &mut out, report));
        assert_eq!(code, 6, "{said}");
        assert_eq!(out, b"1 - 0 0 /\n8 - 0 0 /s\n");
        assert!(
            said.starts_with("bcm: not read: subvolume 7: its path: EIO\n"),
            "{said}"
        );
    }

    #[test]
    fn a_live_subvolume_that_no_folder_leads_to_is_an_error() {
        let subvol = |id: u32, state, path: &str| {
            let s = Subvol {
                id,
                ro: false,
                snapshot: true,
                state,
                creation_parent: 1,
                fs_path_parent: 1,
                path: path.into(),
            };
            (u64::from(id), Ok(s))
        };
        let live = bcm_core::listing::SubvolState::Live;
        let deleted = bcm_core::listing::SubvolState::Deleted;
        for (state, want) in [(live, 6), (deleted, 0)] {
            let found = vec![subvol(1, live, "/"), subvol(2, state, "(ENOENT)")];
            let mut out = Vec::new();
            let (code, said) = ended(|report| subvolumes(found, &mut out, report));
            assert_eq!(code, want, "{said}");
            assert_eq!(out.split(|&b| b == b'\n').count(), 3);
            assert_eq!(said.contains("not read: subvolume 2: no folder"), want != 0);
        }

        let img = TestTree::new().dir("d").unreached(&[2, 5]);
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths), (6, vec!["d".to_owned()]), "{said}");
        assert!(said.starts_with("bcm: not read: /: no folder leads to these subvolumes, "));
        assert!(said.contains(": 2, 5\n"), "{said}");
        // only the whole tree is said to have all of them
        for (path, recursive) in [(&[b"d".to_vec()][..], true), (&[], false)] {
            let list =
                |report: &mut Report<'_>| list(&img, path, recursive, &mut Vec::new(), report);
            assert_eq!(ended(list).0, 0);
        }
    }

    #[test]
    fn a_wrong_count_alone_is_a_note_that_names_the_file() {
        let img = TestTree::new()
            .dir("d")
            .file("d/f", b"12")
            .doubtful("d/f", 512);
        let path = [b"d".to_vec(), b"f".to_vec()];
        let mut out = Vec::new();
        let (code, said) = ended(|report| cat(&img, &path, 9, &mut out, report));
        assert_eq!((code, &out[..]), (0, &b"12"[..]), "{said}");
        assert!(said.starts_with("bcm: note: /d/f: its extents are wrong; "));
        assert_eq!(said.lines().count(), 1, "{said}");

        let img = img.damaged();
        let (code, said) = ended(|report| cat(&img, &path, 9, &mut Vec::new(), report));
        assert_eq!(code, 6);
        assert_eq!(said, "bcm: /d/f: its extents are wrong\n");
    }

    #[test]
    fn a_link_whose_target_is_lost_is_not_listed_as_right() {
        let img = TestTree::new()
            .damaged()
            .symlink("counted", b"to")
            .doubtful("counted", 512)
            .symlink("empty", b"")
            .symlink("ended", b"to\0")
            .symlink("good", b"to")
            .symlink("zeroes", b"\0\0");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["ended -> to", "good -> to"]);
        assert!(said.contains("bcm: not read, in all: 3."), "{said}");
    }

    #[test]
    fn a_directory_with_a_path_too_long_is_not_entered() {
        let (mut img, mut path) = (TestTree::new(), String::new());
        for _ in 0..130 {
            path += &format!("{}/", "d".repeat(250));
            img = img.dir(path.trim_end_matches('/'));
        }
        let (code, paths, _) = listed(&img);
        assert_eq!((code, paths.len()), (0, 130));

        let img = img
            .dir(&format!("{path}{}", "e".repeat(250)))
            .file(&format!("{path}{}/f", "e".repeat(250)), b"1")
            .file(&format!("{path}z"), b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths.len()), (6, 131), "{said}");
        assert!(paths[130].ends_with("/z"));
        assert!(said.contains(": a directory whose path is too long;"));
        assert!(said.len() < 2000, "{}", said.len());
    }

    fn run_args(a: &[&str]) -> (i32, String, String) {
        let args: Vec<OsString> = a.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&args, &mut out, &mut err);
        (
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    }

    #[test]
    fn help_and_version() {
        let (code, out, _) = run_args(&[]);
        assert_eq!(code, 0);
        assert!(out.starts_with("usage: bcm"));
        let (code, out, _) = run_args(&["version"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("bcm ") && out.contains(upstream_short()));
        assert_ne!(upstream_short(), "unknown");
    }

    #[test]
    fn usage_errors_exit_2() {
        let (code, out, err) = run_args(&["frobnicate"]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(err.starts_with("bcm: unknown command"));
    }

    #[test]
    fn a_missing_image_is_a_host_error() {
        let missing = std::env::temp_dir().join("bcm-test-no-such-image.img");
        let p = missing.to_str().unwrap_or("bcm-test-no-such-image.img");
        for cmd in [
            &["list", p][..],
            &["cat", p, "a"],
            &["show-super", p],
            &["export", p, "out"],
            &["subvolumes", p],
        ] {
            let (code, _, err) = run_args(cmd);
            assert_eq!(code, Class::HostIo.exit_code(), "{cmd:?}: {err}");
            assert!(err.contains("bcm-test-no-such-image.img"));
        }
    }

    #[test]
    fn output_over_the_limit_is_refused() {
        let img = TestTree::new().file("f", b"12345678901");
        let cat = |img: &TestTree, max| cat_to(img, &[b"f".to_vec()], max, &mut Vec::new());
        assert_eq!(cat(&img, 11), Ok(()));
        let e = cat(&img, 10).unwrap_err();
        assert_eq!(e.class, Class::TooBig);
        assert!(
            e.msg
                .ends_with("(raise it with --max-output BYTES, or --no-limit)")
        );

        let e = cat(&img.damaged(), 10).unwrap_err();
        assert_eq!(e.class, Class::TooBig);
        assert!(
            e.msg
                .contains("this size may be wrong; if it looks right, use a larger ")
        );
        assert!(e.msg.ends_with(" --max-output BYTES, or --no-limit)"));
    }
}
