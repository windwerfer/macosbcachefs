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
| G17 | The checks of `trust.rs` have unit tests only; none has run on an image yet | open |
| G18 | What APFS does with names that are not UTF-8, with two spellings of one letter and with long link targets is written in `scripts/images/expected.tsv` from documentation; the [test images](test-images.md) have not been checked on a Mac | closed 2026-12-25: checked on macOS 15 and 26, as written ([works](works.md)) |
| G19 | The RCU's own tests (`urcu_tests.rs`) were in Linux's test build only, so they had run on no Mac, and neither had its stress test (`scripts/test-macos.sh --stress`). Memory order is weaker on Apple Silicon | stress test closed 2026-12-25: passed on Apple Silicon ([works](works.md)); the ordinary tests are in the Mac's test build, not run there yet |
| G20 | The passphrase prompt puts the terminal's echo back after Ctrl-C and Ctrl-\, but not when another signal ends the program there (`kill`, a hangup): only a handler for the whole process could | open |
| G21 | A file of at most 1 MiB that a local disk takes into memory and then fails to store is not noticed by `bcm export`, which waits for the disk only with larger ones ([choice](agents/choices.md)) | open |
| G22 | A file whose extents hold less than its inode counts is copied under its own name if nothing else says that the image is damaged: a note names it, exit code 0. Whether data is lost, which reads as zeroes, or only the count is wrong cannot be told | open |
| G23 | A tree of so many entries that they take more than 4 GiB of memory (some millions) is refused, exit code 8: its directories have to be exported one at a time. The names of one directory are read at once and are not part of that limit | open |
| G24 | If only some disks of a filesystem are given, `bcm` cannot tell whether they are older than the missing ones: a disk's own data do not show that the filesystem was used later without it. A note on stderr names the missing disk, exit code 0 as long as nothing is found unread | open |
| G25 | On a target that has neither a rename that refuses to replace nor hard links, as exFAT and FAT may, a file that another program makes under the same name in the moment before the rename is replaced by the exported one | open |
| G30 | In a file read through `bcm mount`, damage that only reading finds is an I/O error at that place: what a program read before it, it has already, and may take for right. `cat` has the same limit, `export` does not | open |
| G31 | Through `bcm mount` a folder whose end may be missing gives an I/O error in place of its end. By the source of macOS's client, a small one then shows nothing at all, and a larger one its first part | open |
| G32 | `bcm mount` names a damaged file on stderr by its number, not by its path: the NFS client asks by handle. In Finder there is only the error | open |
| G33 | A `bcm mount` that is killed leaves the mount, and its socket's folder in the temporary folder. On macOS 15 the next access failed after 8 s, later ones after 0 to 1 s, and `umount -f` took 2 s ([works](works.md)). With an access every few seconds macOS unmounted by itself within 67 s | open |
| G34 | `bcm mount` ran on macOS 15 on Intel ([works](works.md)), names that are not UTF-8 or differ only in case included. It has not run on macOS 26 or Apple Silicon, and nobody has used it in Finder by hand: `.DS_Store`, `._` files, Spotlight, names that differ only in the spelling of a letter | open |
| G35 | `bcm mount` shows every time before 1970 as 1970 and after 2106 as 2106, all that NFS version 3 can hold; no extended attributes (G14); free space and size of the filesystem as 0, so `df` says 0 bytes and 100 % full; a folder that ignores case as one that does not | open |
| G36 | That another local user is refused by `bcm mount`, in the mounted folder and at its socket | closed 2026-12-25: on macOS 15 `nobody` was refused at both, at the socket with EACCES ([works](works.md)) |
| G45 | Through `bcm mount` a symlink whose target has more than 1023 bytes gives "File name too long", as macOS would cut it ([pitfall](pitfalls.md)); its size and times are right. `bcm list` shows the target | open |
| G46 | A damaged entry that `bcm mount` refused was left out by `ls`, `find` and `cp -R` on macOS with exit 0 ([works](works.md)). Now it is there as a stand-in, a file without rights that nobody can open ([choices](agents/choices.md)). What is left: its kind, size (1) and time (1970) are made up, also for a folder; plain `tar` ends at it, by its source without naming it ([pitfall](pitfalls.md)) | open: the stand-in has not run on a Mac |
| G47 | Many small files are slow through `bcm mount`: 5000 of a few bytes took `tar` 9.8 s and `ditto` 12.0 s, `bcm export` 4.3 s, in an optimized build ([works](works.md)). With rsize 256 KiB `tar` took 6.0 s, and a large file is read as quickly. `ls -l` made a LOOKUP for each: by the source of macOS's client not for the files, whose attributes it has, but for their `._` names ([pitfall](pitfalls.md)); no answer of ours can spare them | open |
| G48 | A damaged or unverified file of size 0 cannot be opened through `bcm mount`, but `tar` does not open an empty file: by its source it stores it with exit 0 | open |
| G60 | `bcm mount` holds at most 256 MiB of the names of one folder, some millions. A folder with more shows the first of them and then an I/O error, exit code 6 when the mount ends; every name can be opened, and `bcm export` has no such limit | open |
