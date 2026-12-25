# Gaps

Known shortfalls. Numbers are never reused; a closed gap keeps its line.

| Gap | What is missing | State |
|---|---|---|
| G1 | No way to run macOS code in the dev container. Tests need the owner's Macs, or hosted CI once the repository is public | closed 2026-12-24 for all but disks and terminals: `ci.yml` runs on GitHub's Macs ([works](works.md)) |
| G2 | macOS error numbers were not mapped to Linux errnos ([pitfall](pitfalls.md)). `patches/0014` maps all of them in `os/macos_user/errno.rs`; the way back, a Linux errno shown or returned as macOS's, is a front end's job | closed 2026-12-24 ([works](works.md)) |
| G3 | Apple Silicon can only be tested in hosted CI; the owner's Macs are Intel | closed 2026-12-24: `ci.yml` runs there |
| G4 | How to mount in Finder is undecided: NFS or FSKit ([comparison](architecture.md)) | open, goal 3 |
| G5 | Symlinks in `bcachefs-test-images` have no row of their own yet | open, theirs |
| G6 | `patches/0003` (the layout of a journal replay) has no regression test: only a scratch build with a layout-checking allocator shows the difference ([works](works.md)) | open |
| G7 | On macOS a stack trace is the calling thread's only, and starts with the frames of taking it; another thread's is empty and says so | open |
| G8 | On macOS nothing keeps another program from writing to a disk while we read it: `BLK_OPEN_EXCL` claims nothing | open |
| G9 | No check in the repository links for macOS; a one-time link in a scratch folder worked ([works](works.md)) | closed 2026-12-24: `scripts/test-macos.sh` links with Apple's linker |
| G10 | `bcm export` refused to run on macOS until it had its own writer. It has one now, `crates/bcm/src/host.rs` | closed 2026-12-25: its tests pass on Macs, Intel and Apple Silicon ([works](works.md)) |
| G11 | No licence check (cargo-deny) of `crates/`; all its third-party crates are in the engine's lockfile too | open until the first green run of `quality.yml` |
| G12 | `scripts/import-reader.sh` has no automatic test; it was tried by hand ([works](works.md)) | open |
| G13 | Upstream's lockfile pins `ctutils` 0.4.2 and `serde_json` 1.0.150, which have published advisories (RUSTSEC-2026-0385, -0649, -0650, -0659). Our programs are built from `crates/Cargo.lock`, which has a fixed `ctutils` and no `serde_json`; only the `bcachefs` program of `build-linux.sh`, a test tool, has them | open until the upstream pin moves |
| G14 | `bcm export` copies no extended attributes and does not say which files had some | open |
| G15 | A wrong entry that leads to a file which remembers no name, because the one it remembered was removed, cannot be told from a right one: the image holds nothing against it | open |
| G16 | A snapshot taken while a truncate, insert or collapse was running can hold the half-done state; the unfinished operation names only the subvolume it ran in, so the copy in the snapshot is not reported | open |
| G17 | The checks of `trust.rs` had unit tests only | closed 2026-12-25: they ran on [images made for them](test-images.md), and each one switched off turns the image tests red ([works](works.md)) |
| G18 | What APFS does with names that are not UTF-8, with two spellings of one letter and with long link targets is written in `scripts/images/expected.tsv` from documentation; the [test images](test-images.md) have not been checked on a Mac | closed 2026-12-25: checked on macOS 15 and 26, as written ([works](works.md)) |
| G19 | The RCU's own tests (`urcu_tests.rs`) were in Linux's test build only, so they had run on no Mac, and neither had its stress test (`scripts/test-macos.sh --stress`). Memory order is weaker on Apple Silicon | closed 2026-12-25: both ran on Apple Silicon, the ordinary ones on Intel too ([works](works.md)) |
| G20 | The passphrase prompt puts the terminal's echo back after Ctrl-C and Ctrl-\, but not when another signal ends the program there (`kill`, a hangup): only a handler for the whole process could | open |
| G21 | A file of at most 1 MiB that a local disk takes into memory and then fails to store is not noticed by `bcm export`, which waits for the disk only with larger ones ([choice](agents/choices.md)) | open |
| G22 | A file whose extents hold less than its inode counts is copied under its own name if nothing else says that the image is damaged: a note names it, exit code 0. Whether data is lost, which reads as zeroes, or only the count is wrong cannot be told | open |
| G23 | A tree of so many entries that they take more than 4 GiB of memory (some millions) is refused, exit code 8: its directories have to be exported one at a time. The names of one directory are read at once and are not part of that limit | open |
| G24 | If only some disks of a filesystem are given, `bcm` cannot tell whether they are older than the missing ones: a disk's own data do not show that the filesystem was used later without it. A note on stderr names the missing disk, exit code 0 as long as nothing is found unread | open |
| G25 | On a target that has neither a rename that refuses to replace nor hard links, as exFAT and FAT may, a file that another program makes under the same name in the moment before the rename is replaced by the exported one | open |
| G26 | The image tests compare what an export names, as what, and its numbers, but not the reasons it gives, its first sentence and its advice, nor the line on files without a checksum. In rows other than those of the profile `trust` only the numbers of copied files, links and special files are compared, and that a healthy one gets no note. Unit tests cover those texts | open |
| G27 | The [damaged copies](test-images.md#damaged-copies) have changed bits, but no checksum made again: a hostile image with right checksums over wrong contents is tried only by the made rows (`trust`, versions, features) | open |
| G28 | If the beginnings of the last flushes in the journal of a filesystem that was not shut down cleanly are destroyed, by more than their magic, and nothing newer is behind them, they look like space never written, and `fs/` keeps nothing of them. `bcm` then reads an older state with exit code 0 and the note of any disk not removed safely, and does not know how many flushes are gone. The same if a flush's number changed into another one still in use, if the journal has no checksums, or if a disk was not given. `hostile.py` calls it a failure if the state is not the one directly before the newest flush | open, smaller since 2026-12-25 |
| G37 | In a superblock without a checksum, as old versions of `format` made them, a changed bit is noticed only if copies with the same sequence number differ. A copy whose sequence number itself grew by the damage looks like a newer one: it is believed, with the note that nothing vouches for its fields, exit code 0. So is a first copy that by the damage claims to be the only one | open |
| G50 | Whether a disk was pulled out while the newest flush of the journal was written, or that flush was damaged later, nothing on the disk tells. `bcm` takes both for the first: a note and exit code 0, though changes that a program was told are stored may be missing | open: cannot be told |
| G51 | What a damaged flush held, and what the btree nodes got after it, is left out, and `bcm export --rescue` cannot reach it: `fs/` skips everything newer than the entry it goes back to, and has no option against that | open |
| G52 | That `bcm` notices a disk still marked clean though it was used since (`used_since_clean()`) has no test: no row of the bundle is such an image | open |
