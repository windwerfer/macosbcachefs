// SPDX-License-Identifier: GPL-2.0
//! The command line. A path inside an image is given as `list` prints it:
//! `/`-separated, with `\xHH` and `\\` escapes, so any byte name can be
//! named from any command line.

use crate::error::{Class, Error, Result};
use crate::names::unescape;
use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "\
usage: bcm <command> [--passphrase-file FILE] <image> [args]

Reads a bcachefs image file, read-only.

  bcm show-super <image>              the superblock
  bcm list [-R] <image> [path]        a directory's entries (-R: the whole tree below it)
  bcm cat [limit] <image> <path>      a file's contents, to stdout
  bcm export [limit] [--rescue [--all]] <image> <dir> [path]
                                      the tree below path (default: all), into dir
  bcm subvolumes <image>              every subvolume and snapshot: ID, flags,
                                      the subvolume it was made from, the one
                                      it lives in, and its path
  bcm mount <image> [folder]          the image as a read-only folder of this Mac, until
                                      Ctrl-C or until it is ejected
  bcm version

limit: --max-output BYTES (default 64 GiB) or --no-limit: the most cat or export
writes, counting holes; past it nothing is written. Of a damaged image export
leaves out a file that is larger alone, as its size may be the damage, and names
it. With --rescue alone only what is saved counts. Export writes holes and
zero blocks sparse where the host can. It never overwrites
a file: one that is there already ends it, and so does a full disk.

What a damaged image does not give is left out: list and export name it on
stderr (the first 100) and exit with 6. List also names there what it prints but
cannot verify. Export ends with how many files it copied and how many it
skipped, and lists those in bcm-skipped.txt in dir (at most 16 MiB;
bcm-skipped-2.txt and so on if the image or dir has that name). If it stopped
early (a full disk), it says where: what comes after that is not listed.
It skips two kinds. A damaged file: its data cannot all be read, or is known not
to be all. And a file that cannot be verified: it reads well, but the index that
leads to it is damaged, so nobody can tell whether it is right; probably it is.
--rescue saves those, and only those: export without it first, then with it into
the same dir; or both at once with --rescue --all. They never get their own
names: a damaged file is NAME.incomplete, each part at its place, zeroes for what
could not be read; one that cannot be verified is photo.unverified.jpg. The exit
code stays 6. bcm repairs nothing. Copy a dying disk with ddrescue first, then
give bcm the copy. A disk pulled out while in use, or a power cut, can leave the last
write to the journal incomplete, and a damaged one looks the same. bcm then reads the
state before it; a note says so, and when the disk was last plugged in, and the exit
code stays 0. If the state is older than that, or nobody can tell, that is damage: exit
code 6. --rescue cannot bring back what is newer. Rescue your files before you repair a
damaged disk or use it on a Linux computer: this can remove the signs of the damage.
Repair only a copy.
The file that export was writing when it was killed is NAME.incomplete too.

Export gives files and directories their permissions and the time of their last
change, but not their owner, nor setuid, setgid and sticky. Symlinks are written as
they are, wherever they lead, and never followed. Each name of a file with several
hard links becomes a file of its own. Pipes, sockets and devices are left out and
counted. Extended attributes are not copied, and nothing says which files had some.
A name that dir's disk does not take, or takes for the same as one before it (README
and Readme on most Macs), is left out, a directory with all in it. It is named, never
changed, and the rest is exported: exit code 7.

An experiment: mount shows the image at folder, an empty one of yours, through
macOS's own NFS client. No other user gets in. A damaged file, or one that cannot be
verified, gives an input/output error, and so does the end of a folder that
may not be all; stderr names them by their numbers. A symlink to a path of more than
1023 bytes, which macOS would cut, cannot be read: it is named too, exit code 7. Without
folder it prints the command that mounts it, and ends once that is unmounted: unmount it
before Ctrl-C.

An encrypted filesystem's passphrase is asked for on the console, or read as one
line from a pipe or file on stdin; --passphrase-file reads it from the first line of
FILE.

An image on several files is given as a list, separated by `:` as in
PATH; a file whose own name has a `:` is taken as it is. Give all disks of a filesystem:
if one is missing a note says so, as the others can be an old state. Paths inside the image
are /-separated; write a byte as \\xHH and a backslash as \\\\.
Exit codes: 0 ok, 2 usage, 3 host I/O, 4 image refused, 5 not found, 6 read error,
or the image is damaged and files may be missing or wrong in what was read (stderr says
so; also for a path that is not found, if the damage can be why), 7 export left out a
name that the target does not take, or mount a symlink, 8 over the output limit: nothing
written, or more files and folders than bcm holds in memory (some millions): export or list
the directories one at a time.
If several apply: that of the error that ended the command early; else 3, a file that
could not be written; else 6; else 7.";

/// What cat or export may write without --max-output: a damaged inode can
/// claim an exabyte, and its holes would be written out as zeroes.
pub const DEFAULT_MAX_OUTPUT: u64 = 64 << 30;

/// The filesystem a command reads, and what unlocks it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// One path, or every member's, joined as in PATH.
    pub image: PathBuf,
    pub passphrase_file: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    ShowSuper {
        source: Source,
    },
    List {
        source: Source,
        path: Vec<Vec<u8>>,
        recursive: bool,
    },
    Cat {
        source: Source,
        path: Vec<Vec<u8>>,
        max_output: u64,
    },
    Export {
        source: Source,
        dir: PathBuf,
        path: Vec<Vec<u8>>,
        max_output: u64,
        rescue: bool,
        all: bool,
    },
    Subvolumes {
        source: Source,
    },
    Mount {
        source: Source,
        folder: Option<PathBuf>,
    },
    Version,
    Help,
}

fn usage(msg: impl std::fmt::Display) -> Error {
    Error::new(Class::Usage, format!("{msg}\n{USAGE}"))
}

/// The components of @arg, a path inside the image.
pub fn image_path(arg: &OsString) -> Result<Vec<Vec<u8>>> {
    let s = arg
        .to_str()
        .ok_or_else(|| usage(format!("{arg:?} is not Unicode: escape its bytes as \\xHH")))?;
    let bytes = unescape(s).map_err(usage)?;
    let mut out = Vec::new();
    for c in bytes.split(|&b| b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => return Err(usage("`..` is not supported in a path inside the image")),
            c => out.push(c.to_vec()),
        }
    }
    Ok(out)
}

/// The command @args (without the program name) asks for.
pub fn parse(args: &[OsString]) -> Result<Command> {
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Command::Help);
    };
    let cmd = cmd.to_str().unwrap_or("");
    let limited = matches!(cmd, "cat" | "export");
    let reads_image = matches!(
        cmd,
        "show-super" | "list" | "cat" | "export" | "subvolumes" | "mount"
    );
    let (mut recursive, mut rescue, mut all) = (false, false, false);
    let (mut max_output, mut passphrase_file) = (DEFAULT_MAX_OUTPUT, None);
    let mut args = rest.iter();
    let mut rest: Vec<&OsString> = Vec::new();
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("-R" | "--recursive") if cmd == "list" => recursive = true,
            Some("--rescue") if cmd == "export" => rescue = true,
            Some("--all") if cmd == "export" => all = true,
            Some("--no-limit") if limited => max_output = u64::MAX,
            Some("--max-output") if limited => {
                let v = args.next().and_then(|v| v.to_str());
                max_output = v
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| usage(format!("--max-output needs a byte count, not {v:?}")))?;
            }
            Some("--passphrase-file") if reads_image => {
                let file = args
                    .next()
                    .ok_or_else(|| usage("--passphrase-file needs a file"))?;
                passphrase_file = Some(PathBuf::from(file));
            }
            Some(s) if s.starts_with('-') => return Err(usage(format!("unknown option {a:?}"))),
            _ => rest.push(a),
        }
    }
    if all && !rescue {
        return Err(usage(
            "--all needs --rescue: export without --rescue copies all good files anyway",
        ));
    }
    let n = rest.len();
    let source = || Source {
        image: PathBuf::from(rest[0]),
        passphrase_file: passphrase_file.clone(),
    };
    let path = |i: usize| rest.get(i).map_or(Ok(Vec::new()), |a| image_path(a));
    match (cmd, n) {
        ("show-super", 1) => Ok(Command::ShowSuper { source: source() }),
        ("list", 1 | 2) => Ok(Command::List {
            source: source(),
            path: path(1)?,
            recursive,
        }),
        ("cat", 2) => Ok(Command::Cat {
            source: source(),
            path: path(1)?,
            max_output,
        }),
        ("export", 2 | 3) => Ok(Command::Export {
            source: source(),
            dir: PathBuf::from(rest[1]),
            path: path(2)?,
            max_output,
            rescue,
            all,
        }),
        ("subvolumes", 1) => Ok(Command::Subvolumes { source: source() }),
        ("mount", 1 | 2) => Ok(Command::Mount {
            source: source(),
            folder: rest.get(1).map(PathBuf::from),
        }),
        ("version" | "--version", 0) => Ok(Command::Version),
        ("help" | "--help" | "-h", _) => Ok(Command::Help),
        ("show-super" | "list" | "cat" | "export" | "subvolumes" | "mount" | "version", _) => {
            Err(usage(format!("wrong number of arguments for {cmd}")))
        }
        _ => Err(usage(format!("unknown command {cmd:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_fits_a_window() {
        for line in USAGE.lines() {
            assert!(line.len() <= 100, "{line}");
        }
    }

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    fn image(a: &str) -> Source {
        Source {
            image: a.into(),
            passphrase_file: None,
        }
    }

    fn parsed(a: &[&str]) -> Result<Command> {
        parse(&args(a))
    }

    #[test]
    fn commands() {
        assert_eq!(parsed(&[]), Ok(Command::Help));
        assert_eq!(parsed(&["--help"]), Ok(Command::Help));
        assert_eq!(parsed(&["version"]), Ok(Command::Version));
        assert_eq!(
            parsed(&["show-super", "a.img"]),
            Ok(Command::ShowSuper {
                source: image("a.img")
            })
        );
        assert_eq!(
            parsed(&["list", "-R", "a.img", "/d/e"]),
            Ok(Command::List {
                source: image("a.img"),
                path: vec![b"d".to_vec(), b"e".to_vec()],
                recursive: true
            })
        );
        assert_eq!(
            parsed(&["list", "a.img"]),
            Ok(Command::List {
                source: image("a.img"),
                path: vec![],
                recursive: false
            })
        );
        assert_eq!(
            parsed(&["cat", "a.img", "x/\\xff\\\\y"]),
            Ok(Command::Cat {
                source: image("a.img"),
                path: vec![b"x".to_vec(), b"\xff\\y".to_vec()],
                max_output: DEFAULT_MAX_OUTPUT
            })
        );
        assert_eq!(
            parsed(&["subvolumes", "a.img"]),
            Ok(Command::Subvolumes {
                source: image("a.img")
            })
        );
        assert_eq!(
            parsed(&["export", "a.img", "out"]),
            Ok(Command::Export {
                source: image("a.img"),
                dir: "out".into(),
                path: vec![],
                max_output: DEFAULT_MAX_OUTPUT,
                rescue: false,
                all: false
            })
        );
        assert!(matches!(
            parsed(&["export", "a.img", "--rescue", "out"]),
            Ok(Command::Export {
                rescue: true,
                all: false,
                ..
            })
        ));
        assert!(matches!(
            parsed(&["export", "--all", "--rescue", "a.img", "out"]),
            Ok(Command::Export {
                rescue: true,
                all: true,
                ..
            })
        ));
        for (a, folder) in [
            (&["mount", "a.img"][..], None),
            (&["mount", "a.img", "at"][..], Some("at".into())),
        ] {
            let source = image("a.img");
            assert_eq!(parsed(a), Ok(Command::Mount { source, folder }));
        }
        let alone = parsed(&["export", "--all", "a.img", "out"]).unwrap_err();
        assert_eq!(alone.class, Class::Usage);
        assert!(alone.msg.starts_with("--all needs --rescue: "));
    }

    #[test]
    fn passphrase_files() {
        let file = |a: &[&str]| match parsed(a) {
            Ok(
                Command::ShowSuper { source }
                | Command::List { source, .. }
                | Command::Cat { source, .. }
                | Command::Export { source, .. }
                | Command::Subvolumes { source }
                | Command::Mount { source, .. },
            ) => source.passphrase_file,
            _ => None,
        };
        for a in [
            &["show-super", "--passphrase-file", "p", "a.img"][..],
            &["list", "a.img", "--passphrase-file", "p"],
            &["cat", "--passphrase-file", "p", "a.img", "f"],
            &["export", "a.img", "--passphrase-file", "p", "out"],
            &["subvolumes", "--passphrase-file", "p", "a.img"],
            &["mount", "--passphrase-file", "p", "a.img", "at"],
        ] {
            assert_eq!(file(a), Some("p".into()), "{a:?}");
        }
        assert_eq!(file(&["list", "a.img"]), None);
        for a in [
            &["list", "a.img", "--passphrase-file"][..],
            &["version", "--passphrase-file", "p"],
        ] {
            assert_eq!(parsed(a).unwrap_err().class, Class::Usage, "{a:?}");
        }
    }

    #[test]
    fn output_limits() {
        let max = |a: &[&str]| match parsed(a) {
            Ok(Command::Cat { max_output, .. } | Command::Export { max_output, .. }) => {
                Some(max_output)
            }
            _ => None,
        };
        assert_eq!(max(&["cat", "--max-output", "10", "a.img", "p"]), Some(10));
        assert_eq!(
            max(&["export", "a.img", "out", "--no-limit"]),
            Some(u64::MAX)
        );
        for a in [
            &["cat", "--max-output", "a.img", "p"][..],
            &["cat", "a.img", "p", "--max-output"],
            &["cat", "--max-output", "-1", "a.img", "p"],
            &["list", "--no-limit", "a.img"],
        ] {
            assert_eq!(parsed(a).unwrap_err().class, Class::Usage, "{a:?}");
        }
    }

    #[test]
    fn mistakes_are_usage_errors() {
        for a in [
            &["nope"][..],
            &["cat", "a.img"],
            &["show-super"],
            &["list", "-x", "a.img"],
            &["cat", "-R", "a.img", "p"],
            &["cat", "--rescue", "a.img", "p"],
            &["cat", "--all", "a.img", "p"],
            &["cat", "a.img", "a/../b"],
            &["cat", "a.img", "bad\\q"],
            &["version", "x"],
            &["subvolumes"],
            &["mount"],
            &["mount", "a.img", "at", "/x"],
            &["subvolumes", "a.img", "/x"],
            &["subvolumes", "-R", "a.img"],
        ] {
            let e = parsed(a).unwrap_err();
            assert_eq!(e.class, Class::Usage, "{a:?}");
            assert!(e.msg.contains("usage: bcm"));
        }
    }

    #[test]
    fn paths() {
        assert_eq!(image_path(&"/".into()), Ok(vec![]));
        assert_eq!(
            image_path(&"./a//b/".into()),
            Ok(vec![b"a".to_vec(), b"b".to_vec()])
        );
    }
}
