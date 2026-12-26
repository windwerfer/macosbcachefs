# Test images: the reader on real filesystems

`bcm` is checked on real bcachefs images against what the image is known to hold. The images come from
`bcachefs-test-images`, at the commit in [`TEST_IMAGES`](../TEST_IMAGES); its `docs/format.md` describes manifests
and bundles. Image files only: no device, mount, loop device or root.

## Running it

| Where | Command | What it does |
|---|---|---|
| Linux | `scripts/images/bundle.sh small` | builds the engine's `bcachefs`, `bcm` and the generator's fixture; makes the images, packs them, checks `bcm`, records its answers. The bundle is `/var/tmp/macbcachefs/images-small/bundle` |
| Linux, and for each push to `main` | `scripts/images/bundle.sh full` | also old versions, lz4, gzip, large folders, many snapshots |
| Linux | `scripts/images/bundle.sh mount` | a few rows, and an image with one large file, for `scripts/mount-trial.sh` on a Mac |
| a Mac, or Linux | `scripts/images/check.sh BUNDLE` | builds `bcm` and compares it with the bundle; runs no other bcachefs program. `--row ROW` takes one row |
| a Mac, or Linux | `scripts/images/check.sh BUNDLE --hostile` | the same `bcm` on damaged copies of the images: [below](#damaged-copies) |
| Linux | `scripts/images/test-check.sh` | the tests of the check itself, with a stand-in for `bcm` |

Ubuntu needs the packages of `scripts/apt-packages.txt` and `scripts/images/apt-packages.txt`; `scripts/cloud-setup.sh` installs
them. A bundle holds answers only if every check passed when it was made; without them `check.sh` refuses it.

## What is compared

1. The generator's manifest is the truth. It is made from a seed, without bcachefs, and must be the one committed
   in `bcachefs-test-images`.
2. `show-super` on Linux is compared with upstream's own program.
3. What no manifest can know (the superblock's text, times that `format` set, what a killed `format` left) is
   recorded on Linux and must be the same elsewhere, byte for byte.

| Command | Check |
|---|---|
| `list -R` | each entry's kind, mode, size, time and link target; the whole text as on Linux |
| `cat` | the hash of up to 40 files a row (5 if encrypted, 10 of `trust`); a path that is not there: exit code 5, in the row `damaged-inodes` also 6; in the row `casefold`, other cases |
| `subvolumes` | the text that follows from the generator's operations |
| `show-super` | upstream's text, but for the part about the host's disk |
| `export`, only with `--export` | everything it wrote, compared with the manifest: next section |
| `export --rescue`, only with `--export` | the rows below: what it saved, under which name, with whose data |
| refusals | exit code, message, and no output |
| every row that was shut down | no answer calls it an older state or a disk not removed safely; `unclean` and `cut-off` were not shut down |
| damaged rows | exit code 6, the damaged entry named, everything healthy still right |
| encrypted | nothing without the right passphrase, which no message prints |

After **every run** of `bcm` each image file must have the SHA-256 it had before. A run has a time limit
(`--limit`, 120 seconds), a pipe as its stdin, and may not write a file over 256 MiB. An exit code that `bcm` does not define
is a crash. How often `bcm` was run for each command is recorded too: if a check is left out elsewhere, that
fails. The number depends on the images, as the killed `format` leaves another number of files each time. Images are unpacked one row at a time and read in blocks.

## Entries, inodes and data that do not agree

The generator's profile `trust` proves the checks of `crates/bcm/src/trust.rs` and of a damaged btree node of the inodes
on images. Its row `trust` is healthy: hard links, one with the name its inode remembered removed and one renamed, a pipe, a
socket, device nodes, nested, renamed and deleted subvolumes, snapshots. Nothing of it may be refused or saved. The other rows
are that image with one kind of damage:

| Row | What is damaged |
|---|---|
| `wrong-entries` | entries that lead to another file, folder or subvolume; entries of another type than their inode; a lost name of a hard link; a symlink without its data, and one shorter than its inode says |
| `cut-off`, `cut-off-clean` | files of which a truncate, an insert or a collapse was begun; without and with a clean shutdown. The first is given with its new, shorter size and is right ([choice](agents/choices.md)); the other two are refused. A fourth file, whose insert was finished, is right |
| `damaged-inodes` | one bit in a btree node of the inodes: the mode of one folder. Everything with its inode in that node cannot be verified; `list` has to name it, the first 100, and nothing else |

There **every** difference from `trust` is a line of `scripts/images/expected.tsv`, by hand from the generator's ops: what
`list -R` names and leaves out, what `cat` refuses, what `export` leaves out and `--rescue` saves. All else must be right, with
exit code 6 for the whole image. Only what lies in the damaged node is taken from the bundle's `damaged.tsv`.

In these rows and in `trust` an export, with and without `--rescue`, must name exactly what is expected, as "not read", "not
verified" or "not supported", on stderr and in its list, and its last words must give the right numbers. A folder with its
inode in the damaged node must be named with the remark on its mode and time, and no other folder. What is not compared:
[G26](gaps.md).

## Export

`--export` switches it on, for `bundle.sh` and `check.sh`; a run without it says so ([G18](gaps.md)). Make the bundle with it
too: the row `unclean` needs the content recorded.

Differences that are right are in `scripts/images/expected.tsv`, by hand and by row: pipes, which are left out and counted; on
a Mac names that are not UTF-8, the second of two names that differ in case, and a link target that is too long. Any
other entry left out must be named on stderr or in the list. Any other difference fails, and so does an expected
one that does not occur.

The file also says how a Mac's volume treats such names. The check tries that itself, without `bcm`, prints what it found
("the volume exported to: ..."; on GitHub a notice of the run) and fails where the file is wrong. A volume that heeds case
fails for that reason: use the default kind. It was found as written on macOS 15 and 26
([works](works.md)). Mode bits above 0777 and a link's own mode are not compared.

## Damaged copies

`scripts/images/check.sh BUNDLE --hostile` runs `bcm` on damaged copies of the images (`scripts/images/hostile.py`).
`bcachefs-test-images` makes 32 of each image file from a seed: 8 cut short, 24 with 1 to 32 bits changed in a block in use.
Without more options that is the row `unclean`, whose journal has to be replayed; `--wide` takes every row that is not refused or damaged as it is, `--row ROW` one,
`--seeds N` N times 32 variants, `--jobs N` N at a time. `--limit` and `--memory` bound each run: 60 seconds, 2 GiB held in memory.
The bundle has to be made with `--export`.

Each copy is asked with `show-super`, `list -R`, `subvolumes`, `export`, `export --rescue`, and `cat` of up to two files that
the export did not give and two that it gave. **A failure is:**

- a crash, a signal, an exit code that `bcm` does not define, a hang, too much memory, or a change of the damaged image, looked
  for after every run; exit code 2, 3 or 5 (not found), which do not say that the image is damaged; an error without a message; an export with exit code 6 and without its last words;
- **with exit code 0:** any answer that is not the undamaged image's, named on stderr or not, or a file that is missing;
- **with any exit code:** a file or folder under its real name that is not right and that no message names, or one that is not
  in the image; a file saved by `--rescue` that is not named.

**What nobody can decide is counted,** printed as "not decided", and no failure:

| Counted | Why |
|---|---|
| an older state, said with exit code 6 | Only in the row `unclean`, and only if the damage is in the journal. A file may be missing or shorter there, and have the time at which `format` made it; one that never was in the row, is larger, has data that are not the beginning of the right ones, or another mode, link target or time, is a failure. The journal of a filesystem that was shut down cleanly is not read, so in all other rows any other state is a failure. If `bcm` says only that the image is damaged, it has to name each file and folder that is not right: the btrees can also hold a newer state |
| the state of the flush before the newest, exit code 0, or 5 from `cat` | By the same rules, and only with the note that the disk was not removed safely. `hostile.py` reads the numbers of the flushes in the journal of the undamaged image, and the number up to which `fs/` says that it replayed must be the last but one. A file may be missing only if the journal names it first after that flush. Any other older state needs exit code 6 ([choices](agents/choices.md)) |
| another line of `show-super`, exit code 0 | Only for an image file whose superblock has no checksum, and only if `bcm` says so: [G37](gaps.md) |
| other data in a file with a note, exit code 0 | [G22](gaps.md) |
| something missing, or another line in a listing, with only the exit code to say so | exit code 6 is for the whole image; how much more `bcm` could name is not known here. `list` names an entry whose inode it cannot verify, but only the first 100: such a line is not counted |
| other data under a name with `.unverified` | the name says that nobody could check it |
| a size past the output limit | exit code 8: the size may be right |

A failure, an older state, a note, and what only the exit code or a name with `.unverified` tells are printed with a **recipe**: row, number of the image file, seed, variant, and the size or the
bits. `--row ROW --seed SEED --variant NAME` makes it again, **on the same bundle only**: `format` gives each new bundle other
images, so keep the bundle of a failure. The size and bits alone are enough to change a copy of the image by hand.

## Adding a row

A row comes from `bcachefs-test-images`, never from here. If it must be refused, or is damaged, it needs a line in
`REFUSED` or `DAMAGED` in `scripts/images/check.py`; then its lies in `scripts/images/test_check.py`.
Damage of which every effect is known is better a row of `PLANNED`, with its lines in `scripts/images/expected.tsv`.
