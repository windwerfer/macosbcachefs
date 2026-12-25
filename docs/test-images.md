# Test images: the reader on real filesystems

`bcm` is checked on real bcachefs images against what the image is known to hold. The images come from
`bcachefs-test-images`, at the commit in [`TEST_IMAGES`](../TEST_IMAGES); its `docs/format.md` describes manifests
and bundles. Image files only: no device, mount, loop device or root.

## Running it

| Where | Command | What it does |
|---|---|---|
| Linux | `scripts/images/bundle.sh small` | builds the engine's `bcachefs`, `bcm` and the generator's fixture; makes the images, packs them, checks `bcm`, records its answers. The bundle is `/var/tmp/macbcachefs/images-small/bundle` |
| Linux, before a release | `scripts/images/bundle.sh full` | also old versions, lz4, gzip, large folders, many snapshots |
| a Mac, or Linux | `scripts/images/check.sh BUNDLE` | builds `bcm` and compares it with the bundle; runs no other bcachefs program. `--row ROW` takes one row |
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
| `cat` | the hash of up to 40 files a row (5 if encrypted, 10 of `trust`); a path that is not there; in the row `casefold`, other cases |
| `subvolumes` | the text that follows from the generator's operations |
| `show-super` | upstream's text, but for the part about the host's disk |
| `export`, only with `--export` | everything it wrote, compared with the manifest: next section |
| `export --rescue`, only with `--export` | the rows below: what it saved, under which name, with whose data |
| refusals | exit code, message, and no output |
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
| `cut-off`, `cut-off-clean` | files of which a truncate, an insert or a collapse was begun; without and with a clean shutdown. A fourth file, whose insert was finished, is right |
| `damaged-inodes` | one bit in a btree node of the inodes: the mode of one folder. Everything with its inode in that node cannot be verified |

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

## Adding a row

A row comes from `bcachefs-test-images`, never from here. If it must be refused, or is damaged, it needs a line in
`REFUSED` or `DAMAGED` in `scripts/images/check.py`; then its lies in `scripts/images/test_check.py`.
Damage of which every effect is known is better a row of `PLANNED`, with its lines in `scripts/images/expected.tsv`.
