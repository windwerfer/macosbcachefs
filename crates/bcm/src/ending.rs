// SPDX-License-Identifier: GPL-2.0
//! The last words of an export: short, with numbers instead of names. Each
//! entry was named when it was met, and is in the list.

use crate::damage::{OLDER, State, give_all};

/// The good files and links of an export: those left out were not asked for.
#[derive(Default, Clone, Copy)]
pub struct Good {
    pub copied: u64,
    pub links: u64,
    /// Those of them with data that has no checksum.
    pub unchecked: u64,
    /// Those of them that were named in a note.
    pub noted: u64,
    pub left_out: u64,
    /// Those of them that are not in the target from an export before either.
    pub absent: u64,
}

/// What an export came to.
#[derive(Default)]
pub struct Ending {
    pub good: Good,
    /// Files past the output limit.
    pub too_large: u64,
    /// Special files.
    pub unsupported: u64,
    /// Files that the image does not give, or not whole.
    pub damaged: u64,
    /// Those of them of which a part was kept.
    pub parts: u64,
    /// Files that nobody can tell to be good, as the index is damaged.
    pub unverified: u64,
    /// Those of them that were kept.
    pub unverified_parts: u64,
    /// Directories made whose inodes nobody can tell to be good.
    pub unverified_folders: u64,
    /// Directories that could not be read to their end.
    pub folders: u64,
    /// What the target did not take, or not as it should.
    pub unwritten: u64,
    /// Entries left out because the target does not take their names.
    pub names: u64,
    /// The name of the list of all that is not there, or why there is none.
    pub list: Option<Result<String, String>>,
    /// Where it stopped early.
    pub stopped: Option<String>,
    /// The image was read in an older state than its newest.
    pub older: bool,
    /// What to say of a disk that was not removed safely.
    pub last_use: Option<String>,
    /// What was to be exported could not be read at all.
    pub nothing: bool,
    pub rescue: bool,
}

/// What an older state means for an export.
const CAN_BE_MISSING: &str = "newer files or changes can be missing";

/// @n of something: @one, or @many.
fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// How many there are of a kind, and what one and what many are called.
type Kind = (u64, &'static str, &'static str);

impl Ending {
    fn any_lost(&self) -> bool {
        let read = self.damaged + self.unverified + self.unverified_folders + self.folders;
        read + self.unwritten + self.too_large + self.names != 0
    }

    /// How old the state is, if the first line does not say it.
    fn how_old(&self, early: bool, state: State) -> String {
        match &self.last_use {
            _ if self.older && !early && state == State::Damaged => String::new(),
            _ if self.older => format!("\n  {OLDER}: {CAN_BE_MISSING}"),
            Some(last_use) => format!("\n  {last_use}"),
            None => String::new(),
        }
    }

    /// The first line of it.
    fn headline(&self, state: State, why: &str, copied: &str) -> String {
        match (&self.stopped, state) {
            _ if self.nothing => format!("Export finished, but nothing was copied: {why}"),
            (Some(path), _) => {
                format!(
                    "Export stopped at {path}: {why}. What comes after it was not copied; links come last."
                )
            }
            (None, State::Damaged) if self.older => {
                format!("Export finished, but {OLDER}: {CAN_BE_MISSING}.")
            }
            (None, State::Damaged) => "Export finished, but the image is damaged.".into(),
            (None, State::DiskMissing(given, disks)) => format!(
                "Export finished, but a disk of this file system is missing ({given} of {disks} \
                 given)."
            ),
            (None, _) if self.any_lost() => "Export finished with errors.".into(),
            (None, _) if self.good.absent != 0 => {
                "Export finished. No damaged files, but some good ones are not here yet.".into()
            }
            (None, _) if self.good.left_out != 0 => {
                "Export finished. There is nothing to rescue.".into()
            }
            (None, _) => format!("Export finished. {copied}."),
        }
    }

    /// It in words, of an image in this @state. @why is what stopped it.
    pub fn text(&self, state: State, why: &str) -> String {
        let copied = count(self.good.copied, "file copied", "files copied");
        let mut text = self.headline(state, why, &copied);
        let early = self.nothing || self.stopped.is_some();
        if let (true, State::DiskMissing(given, disks)) = (early, state) {
            text +=
                &format!("\n  a disk of this file system is missing ({given} of {disks} given)");
        }
        text += &self.how_old(early, state);
        let whole = !early && state == State::Healthy && !self.any_lost();
        if !whole && (self.good.copied != 0 || (self.older && !early)) {
            text += &format!("\n  {copied}");
        }
        if self.good.links != 0 {
            text += &format!(
                "\n  {}",
                count(self.good.links, "link copied", "links copied")
            );
        }
        if self.good.unchecked != 0 {
            text += "\n  ";
            text += &count(
                self.good.unchecked,
                "file has no checksum, so damage in it cannot be noticed.",
                "files have no checksums, so damage in them cannot be noticed.",
            );
        }
        if self.good.noted != 0 {
            text += "\n  ";
            text += &count(
                self.good.noted,
                "copied file has a note, see above",
                "copied files have a note, see above",
            );
        }
        let disk_missing = matches!(state, State::DiskMissing(..));
        self.lost(disk_missing, &mut text);
        if self.good.left_out != 0 {
            let files = "good files left out: --rescue --all copies them too";
            text += "\n  ";
            text += &count(
                self.good.left_out,
                "good file left out: --rescue --all copies it too",
                files,
            );
        }
        if self.good.absent != 0 {
            text += "\n  ";
            text += &count(
                self.good.absent,
                "of these is not in this folder from an export before",
                "of these are not in this folder from an export before",
            );
        }
        if self.too_large != 0 {
            text += "\n  ";
            text += &count(
                self.too_large,
                "file left out because of the output limit",
                "files left out because of the output limit",
            );
        }
        if self.unsupported != 0 {
            text += "\n  ";
            text += &count(
                self.unsupported,
                "special file (a pipe, socket or device) left out",
                "special files (pipes, sockets, devices) left out",
            );
        }
        match &self.list {
            Some(Ok(name)) => text += &format!("\n  (list: {name})"),
            Some(Err(why)) => {
                text += &format!("\n  (the list of them could not be written: {why})");
            }
            None => {}
        }
        if disk_missing {
            text += &format!("\n{} Then export again into an empty folder.", give_all());
            return text;
        }
        let skipped = self.damaged - self.parts + self.unverified - self.unverified_parts;
        if skipped != 0 && !self.rescue {
            let files = if skipped == 1 { "file" } else { "files" };
            text += &format!(
                "\nTo save what can be read of the skipped {files}, run it again with --rescue."
            );
        }
        if self.too_large != 0 {
            text += match self.too_large {
                1 => "\nIf the size of the file left out looks right in the list,",
                _ => "\nIf the sizes of the files left out look right in the list,",
            };
            text += " run it again into an empty folder with --no-limit or a larger --max-output.";
        }
        text
    }

    /// A line for each kind of what is not there, or not known to be good. With a
    /// @disk_missing nobody can tell what is damaged and what is only there.
    fn lost(&self, disk_missing: bool, text: &mut String) {
        let kinds = match disk_missing {
            true => self.without_a_disk(),
            false => self.damaged_kinds(),
        };
        for (n, one, many) in kinds.into_iter().chain(self.other_kinds()) {
            if n != 0 {
                *text += &format!("\n  {}", count(n, one, many));
            }
        }
    }

    fn without_a_disk(&self) -> Vec<Kind> {
        vec![
            (
                self.parts,
                "file saved as NAME.incomplete, as far as it can be read",
                "files saved as NAME.incomplete, as far as they can be read",
            ),
            (
                self.unverified_parts,
                "file saved with .unverified in its name: it is probably fine, but cannot be \
                 verified",
                "files saved with .unverified in their names: they are probably fine, but cannot \
                 be verified",
            ),
            (
                self.damaged - self.parts + self.unverified - self.unverified_parts,
                "file skipped that cannot be read, or not be verified",
                "files skipped that cannot be read, or not be verified",
            ),
        ]
    }

    fn damaged_kinds(&self) -> Vec<Kind> {
        vec![
            (
                self.parts,
                "damaged file saved as NAME.incomplete, as far as it can be read",
                "damaged files saved as NAME.incomplete, as far as they can be read",
            ),
            (
                self.damaged - self.parts,
                "damaged file skipped",
                "damaged files skipped",
            ),
            (
                self.unverified_parts,
                "file saved with .unverified in its name: it is probably fine, but the index that \
                 leads to it is damaged",
                "files saved with .unverified in their names: they are probably fine, but the \
                 index that leads to them is damaged",
            ),
            (
                self.unverified - self.unverified_parts,
                "file skipped that cannot be verified: it is probably fine, but the index that \
                 leads to it is damaged",
                "files skipped that cannot be verified: they are probably fine, but the index \
                 that leads to them is damaged",
            ),
        ]
    }

    fn other_kinds(&self) -> [Kind; 4] {
        [
            (
                self.folders,
                "folder that may hold more files than were found",
                "folders that may hold more files than were found",
            ),
            (
                self.unverified_folders,
                "folder whose mode and time cannot be verified",
                "folders whose mode and time cannot be verified",
            ),
            (
                self.unwritten,
                "problem with writing to the target",
                "problems with writing to the target",
            ),
            (
                self.names,
                "entry left out with all in it: the target does not take its name, or not twice",
                "entries left out with all in them: the target does not take their names, or not \
                 twice",
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copied(copied: u64) -> Good {
        Good {
            copied,
            ..Good::default()
        }
    }

    fn listed() -> Option<Result<String, String>> {
        Some(Ok("bcm-skipped.txt".into()))
    }

    #[test]
    fn r1_r3_a_damaged_image_ends_with_numbers_and_what_to_do() {
        let end = Ending {
            good: copied(1195),
            damaged: 5,
            list: listed(),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             1195 files copied\n  \
             5 damaged files skipped\n  \
             (list: bcm-skipped.txt)\n\
             To save what can be read of the skipped files, run it again with --rescue."
        );
        let one = Ending {
            good: copied(1),
            damaged: 1,
            ..end
        };
        assert_eq!(
            one.text(State::Healthy, ""),
            "Export finished with errors.\n  \
             1 file copied\n  \
             1 damaged file skipped\n  \
             (list: bcm-skipped.txt)\n\
             To save what can be read of the skipped file, run it again with --rescue."
        );
    }

    #[test]
    fn r4_a_rescue_tells_the_parts_from_what_is_lost() {
        let end = Ending {
            damaged: 7,
            parts: 5,
            list: listed(),
            rescue: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             5 damaged files saved as NAME.incomplete, as far as they can be read\n  \
             2 damaged files skipped\n  \
             (list: bcm-skipped.txt)"
        );
    }

    #[test]
    fn files_that_cannot_be_verified_are_counted_apart() {
        let mut end = Ending {
            good: copied(1195),
            damaged: 3,
            unverified: 30000,
            list: listed(),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             1195 files copied\n  \
             3 damaged files skipped\n  \
             30000 files skipped that cannot be verified: they are probably fine, but the index \
             that leads to them is damaged\n  \
             (list: bcm-skipped.txt)\n\
             To save what can be read of the skipped files, run it again with --rescue."
        );
        (
            end.damaged,
            end.unverified,
            end.unverified_parts,
            end.rescue,
        ) = (0, 1, 1, true);
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             1195 files copied\n  \
             1 file saved with .unverified in its name: it is probably fine, but the index that \
             leads to it is damaged\n  \
             (list: bcm-skipped.txt)"
        );
    }

    #[test]
    fn a_rescue_counts_the_good_files_it_leaves_out() {
        let mut end = Ending {
            damaged: 5,
            parts: 5,
            good: Good {
                left_out: 1195,
                ..Good::default()
            },
            rescue: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             5 damaged files saved as NAME.incomplete, as far as they can be read\n  \
             1195 good files left out: --rescue --all copies them too"
        );
        (end.damaged, end.parts, end.good.left_out) = (0, 0, 1);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. There is nothing to rescue.\n  \
             1 good file left out: --rescue --all copies it too"
        );
        (end.good.left_out, end.good.absent) = (3, 2);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. No damaged files, but some good ones are not here yet.\n  \
             3 good files left out: --rescue --all copies them too\n  \
             2 of these are not in this folder from an export before"
        );
    }

    #[test]
    fn r1_damage_is_said_though_no_file_shows_it() {
        let end = Ending {
            good: copied(2),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  2 files copied"
        );
    }

    #[test]
    fn r1_an_older_state_is_said_in_every_ending() {
        let older = "this is an older state of the image: newer files or changes can be missing";
        let mut end = Ending {
            good: copied(2),
            older: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            format!("Export finished, but {older}.\n  2 files copied")
        );
        let said = end.text(State::DiskMissing(1, 2), "");
        let first = "Export finished, but a disk of this file system is missing (1 of 2 given).";
        assert!(said.starts_with(&format!("{first}\n  {older}\n  2 files copied\n")));
        end.stopped = Some("/c".into());
        let said = end.text(State::Damaged, "full");
        assert!(said.starts_with("Export stopped at /c: full."), "{said}");
        assert!(said.ends_with(&format!("\n  {older}\n  2 files copied")));
        let nothing = Ending {
            older: true,
            nothing: true,
            ..Ending::default()
        };
        assert_eq!(
            nothing.text(State::Damaged, "/: EIO"),
            format!("Export finished, but nothing was copied: /: EIO\n  {older}")
        );
    }

    #[test]
    fn a_disk_not_removed_safely_is_said_after_the_first_line() {
        let end = Ending {
            last_use: Some("This disk was not removed safely".into()),
            damaged: 1,
            good: copied(2),
            ..Ending::default()
        };
        let said = end.text(State::Healthy, "");
        let start =
            "Export finished with errors.\n  This disk was not removed safely\n  2 files copied\n";
        assert!(said.starts_with(start), "{said}");
    }

    #[test]
    fn an_intact_image_ends_with_one_line() {
        let mut end = Ending {
            good: copied(1200),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. 1200 files copied."
        );
        end.unsupported = 1;
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. 1200 files copied.\n  \
             1 special file (a pipe, socket or device) left out"
        );
    }

    #[test]
    fn files_without_checksums_are_said_and_change_nothing_else() {
        let mut end = Ending {
            good: Good {
                copied: 7,
                links: 0,
                unchecked: 2,
                ..Good::default()
            },
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. 7 files copied.\n  \
             2 files have no checksums, so damage in them cannot be noticed."
        );
        (end.good.unchecked, end.damaged) = (1, 1);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished with errors.\n  7 files copied\n  \
             1 file has no checksum, so damage in it cannot be noticed.\n  \
             1 damaged file skipped\n\
             To save what can be read of the skipped file, run it again with --rescue."
        );
    }

    #[test]
    fn a_file_past_the_limit_is_not_called_damaged() {
        let mut end = Ending {
            good: copied(3),
            too_large: 1,
            list: listed(),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             3 files copied\n  \
             1 file left out because of the output limit\n  \
             (list: bcm-skipped.txt)\n\
             If the size of the file left out looks right in the list, run it again into an empty \
             folder with --no-limit or a larger --max-output."
        );
        (end.too_large, end.damaged) = (2, 1);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished with errors.\n  \
             3 files copied\n  \
             1 damaged file skipped\n  \
             2 files left out because of the output limit\n  \
             (list: bcm-skipped.txt)\n\
             To save what can be read of the skipped file, run it again with --rescue.\n\
             If the sizes of the files left out look right in the list, run it again into an empty \
             folder with --no-limit or a larger --max-output."
        );
    }

    #[test]
    fn without_a_disk_no_file_is_called_damaged() {
        let mut end = Ending {
            good: copied(3),
            damaged: 2,
            unverified: 1,
            list: listed(),
            ..Ending::default()
        };
        let joined = if cfg!(windows) { ';' } else { ':' };
        let give = format!(
            "Give all its image files together, joined by `{joined}`. Then export again into an \
             empty folder."
        );
        let state = State::DiskMissing(1, 2);
        let first = "Export finished, but a disk of this file system is missing (1 of 2 given).";
        assert_eq!(
            end.text(state, ""),
            format!(
                "{first}\n  3 files copied\n  \
                 3 files skipped that cannot be read, or not be verified\n  \
                 (list: bcm-skipped.txt)\n{give}"
            )
        );
        (end.parts, end.unverified_parts, end.rescue) = (1, 1, true);
        assert_eq!(
            end.text(state, ""),
            format!(
                "{first}\n  3 files copied\n  \
                 1 file saved as NAME.incomplete, as far as it can be read\n  \
                 1 file saved with .unverified in its name: it is probably fine, but cannot be \
                 verified\n  \
                 1 file skipped that cannot be read, or not be verified\n  \
                 (list: bcm-skipped.txt)\n{give}"
            )
        );
        end.stopped = Some("/c".into());
        let stopped = end.text(state, "full");
        assert!(stopped.starts_with("Export stopped at /c: full."));
        assert!(stopped.contains("\n  a disk of this file system is missing (1 of 2 given)\n"));
    }

    #[test]
    fn an_export_that_could_read_nothing_says_so_whatever_the_image() {
        let end = Ending {
            nothing: true,
            ..Ending::default()
        };
        let first = "Export finished, but nothing was copied: /: EIO";
        for state in [State::Healthy, State::Damaged] {
            assert_eq!(end.text(state, "/: EIO"), first);
        }
        let said = end.text(State::DiskMissing(1, 2), "/: EIO");
        let missing = "\n  a disk of this file system is missing (1 of 2 given)\nGive all its ";
        assert!(said.starts_with(&format!("{first}{missing}")), "{said}");
    }

    #[test]
    fn an_export_that_stopped_says_where_first() {
        let end = Ending {
            good: copied(3),
            folders: 1,
            unwritten: 2,
            list: Some(Err("full".into())),
            stopped: Some("/c".into()),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, "out/c: no space"),
            "Export stopped at /c: out/c: no space. What comes after it was not copied; links come last.\n  \
             3 files copied\n  \
             1 folder that may hold more files than were found\n  \
             2 problems with writing to the target\n  \
             (the list of them could not be written: full)"
        );
    }
}
