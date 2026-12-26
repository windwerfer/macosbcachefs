# Choices

Engineering choices agents made on their own, dated, newest first, one or two lines with the reason.

- 2026-12-26: `bcm export` leaves a file whose extents do not fit its inode for the end, when all others are read: whether that is a note
  or damage depends on whether the image is known to be damaged, and only reading shows that. Before, the answer depended on the order of the
  names. The price is one more walk over the extents of each file. Not taken: to look at all files before the first is copied, which on a
  large disk reads the index twice.
- 2026-12-26: `bcm` shows a file whose truncate was cut off with the size that the truncate was to give it, as the next mount would, exit code 0 and
  no note of its own: a disk that was only unplugged is not damaged. Not taken: the old size with a note, as the last block that stays may already
  be written with zeroes past the new end, so the old file need not be whole.
- 2026-12-26: The look at the journal's buckets starts behind the newest entry that the open found whole and ends after 32 in a row
  that begin with an older one, no longer after all. Buckets are filled in ring order, so a single older one proves that nothing newer is behind
  it; 32, as many as `fs/` reads without a search, allow for damaged numbers and lost writes. Without such an entry on a disk, all are
  read. At least 32 reads (fewer in a smaller ring), at most one for each bucket, one at a time. Not taken: samples of a run of blank buckets, as a newer one
  between two samples would be missed ([G55](../gaps.md)); reads in parallel, as `os/macos_user` ends each read before it returns,
  so they need threads of the engine, and `fs/` too has only one reader for each disk.
- 2026-12-26: A whole flush left unread does not count if its time is before the disk's last mount, as for a disk marked clean. It
  counts if it gives no time or has no right checksum, or if the newest entry that was replayed is older than that mount too: then the last mount wrote
  nothing, and what is there is from the use that counts.
- 2026-12-26: The search for what the open missed begins at the bucket of the newest entry that the open found whole, not at the
  highest old number, which can be damaged. Behind the last bucket that begins with a newer number up to four are read whole as long as
  their beginnings are not known: more would cost every healthy disk that discards its journal, for a rarer damage ([G28](../gaps.md)).
- 2026-12-26: `bcm mount` says when it starts that a disk was not removed safely, or what damage is known already, and again when it ends:
  a mount can last for hours, and until then nobody would know that newer files may be missing.
- 2026-12-25: `bcm mount` mounts without `soft` and with `deadtimeout=120` (older: `soft`, 60). With `soft` macOS ends a call after 4 to 30 s,
  whatever the other options say ([pitfall](../pitfalls.md)). Without it macOS waits: 5 s until it calls the server silent, then 120 s
  without any answer until it gives the mount up. That is enough for a disk to start or to try a bad place again, and a killed server
  does not hang the Mac for ever. `intr` stays, so that Ctrl-C ends a program that waits.
- 2026-12-25: If its mount is gone and macOS did not say so, `bcm mount` ends with an error, exit code 3: what was being read then is not
  whole. It looks every 5 s while no connection is open, else every minute, by running `/sbin/mount`: asking the folder itself could hang.
- 2026-12-25: Until the image is open a signal ends `bcm mount` as it ends any program, by one thread that takes all of them; from then on
  that thread hands them to the one that mounts. The engine's threads are started with the signals blocked, as before.
- 2026-12-25: A connection to `bcm mount` without a call within 10 s is closed: eight silent ones kept macOS out. After the first call it
  may be silent, as macOS's own is.
- 2026-12-25: The verifier of a listing in `bcm mount` is a hash of its names. If a client goes on with another one the answer is an I/O error,
  not "bad cookie", which macOS takes for the end of the folder ([pitfall](../pitfalls.md)).
- 2026-12-25: Before `bcm mount` says that a name is not there it looks into the folder's listing: an entry in the wrong place is only
  there, and macOS keeps a "not found". The other way, `nonegnamecache`, would leave the first answer wrong and make macOS ask again for
  each `._` name. The price is reading a folder's names once for its first name that is not there; the last four are kept.
- 2026-12-25: Once `bcm mount` has refused 65,536 files and folders it opens only files it knows to be good, and says so: it cannot keep
  more of them, and a file that was found damaged must not count as good again.
- 2026-12-25: In a folder that ignores case a name that `fs/` cannot fold, one that is not UTF-8 say, is "not found", for `cat` and `list` too:
  no entry can be looked up by it. If the listing has such a name it is damaged, and is shown as such.
- 2026-12-25: `bcm mount` shows an entry that leads to nothing, or may lead to the wrong file, as a file without rights, of size 1 and of 1970,
  instead of refusing its look-up: `ls`, `find` and `cp -R` leave a refused one out without a word, and damage must not look
  like success. Every call but GETATTR is an I/O error for it, which says more than the "Permission denied" of a mode. Size 1, not 0, as `tar`
  does not open an empty file ([pitfall](../pitfalls.md)). The price is made-up attributes; a name that is not in the image stays "not found" ([G46](../gaps.md)).
- 2026-12-25: The number of such a stand-in is a hash of its folder, its name and this run's secret, and its handle has another length than a file's:
  nothing has to be kept for it, however many a hostile image has, and it stays the same for the whole mount.
- 2026-12-25: A folder whose end may be missing keeps its I/O error ([G31](../gaps.md)) and gets no stand-in: that would need a name that the image does not have.
- 2026-12-25: `bcm mount` asks for `rsize` 256 KiB instead of 1 MiB: small files were read faster, a large one about as fast ([works](../works.md)).
- 2026-12-25: A symlink that macOS's NFS client would cut is refused with `NFS3ERR_NAMETOOLONG`, not with an I/O error, as nothing is damaged;
  APFS says the same of such a target. RFC 1813 does not list it for READLINK, but the client hands the number on. `bcm` ends
  with exit code 7, as an export that leaves such a link out.
- 2026-12-25: The server of `bcm mount` keeps up to 8192 inodes: almost every call needs that of its file. What there is against a file
  is still asked for each time. Entries of folders are not kept: whether macOS asks for one twice is to be counted first.
- 2026-12-25: `scripts/mount-trial.sh` checks what is right with a debug build, whose arithmetic is checked, and measures with an optimized
  one. That costs a second build on the Mac.
- 2026-12-25: The first mount experiment is NFS version 3, not 4: its calls stand alone and are few, while 4 needs a state of open files
  and locks. For its locks macOS can be told to keep them itself (`locallocks`).
- 2026-12-25: It listens on a local socket only, never on TCP ([why](../architecture.md)). Apple's man page does not name that way, so
  `scripts/mount-trial.sh` has to prove it on each macOS.
- 2026-12-25: The server is our own code over std: a few procedures, answered one after the other, as the engine has one thread. The
  crate looked at, `nfsserve` (BSD-3-Clause), brings tokio and other crates. Others were not compared closely.
- 2026-12-25: It is a command of `bcm`, not a crate of its own: the rules for damage, the tree and its tests are private to that
  crate. The part that needs no filesystem is in `bcm-core`, as for the other commands.
- 2026-12-25: A mount trusts no more than `cat` does: a damaged file, or one that cannot be verified, fails when it is opened and at each
  read, and the end of a folder that may have more is an I/O error. A name that may lead to the wrong file is listed and leads nowhere (newer: a stand-in, above).
- 2026-12-25: Files in the mount belong to its user, with the image's mode bits but no setuid, setgid or sticky; reading is allowed
  whatever the bits say, as this user can read the image anyway.
- 2026-12-25: Mount options: `soft` and `deadtimeout=60`, so that a server that is gone gives an error and not a hang (newer: above); `actimeo=3600`, as
  the image does not change; `rsize=1048576`, to be measured against the default. Not `nobrowse`: the image is to be seen in Finder.
- 2026-12-25: `bcm mount` blocks SIGINT, SIGTERM and SIGHUP in all threads and waits for them in one, also for `bcm`'s stderr
  thread: a thread that does not block them would let the first Ctrl-C end the process and leave a mount without a server.
- 2026-12-25: After an open that replayed a journal, `bcm` reads the first block of every bucket of the journal, one after another,
  and whole only those that can hold something newer than what was replayed: a search by halves, as `fs/` has it, is what a
  damaged bucket misleads. More than 1,048,576 buckets on one disk are not looked at, and the answer is exit code 6.
- 2026-12-25: A bucket that cannot be read again is exit code 6 after a replay, as nobody can tell what was in it, and the search ends
  there: each further error can take a dying disk many seconds. On a disk marked clean it is the note alone: the state that is
  read is whole.
- 2026-12-25: An entry whose checksum is right once its magic is put back counts as a flush, and so does one with a wrong checksum
  where the next one should be, whatever its number: alone it is the note, with another lost flush exit code 6. Other bits are
  not tried ([G28](../gaps.md)).
- 2026-12-25: A journal that was not shut down cleanly gives a note and exit code 0 if `fs/` went back by one flush at most, and
  exit code 6 if it was more or cannot be told: the owner wants a disk that was only not removed safely to be no error. Missing
  numbers alone, however many, are the note, as the Windows project does it: most were never flushed. A whole flush that was not
  read is damage, as it was written only after all before it. The note gives the time of the last mount, of several disks the
  oldest, and none if they lie more than a minute apart: a computer writes what was saved much later, so no time before the end
  is sure. No time if it is before 2015, in the future or later than the newest journal entry, by the clock that wrote both. The
  files keep their own names.
- 2026-12-25: The superblock says "clean" for some seconds after a mount, and `fs/` then does not read the journal. `bcm` looks in
  the last journal bucket and the next one for an entry newer than the mark, and gives the same note. The entry must be whole and
  not older than the last mount: an older one was lost in an earlier use ([G53](../gaps.md)).
- 2026-12-25: The checksums of one bucket are calculated over twice its size at most: each block of a hostile one can begin an entry
  that claims all the rest. A flush left over then counts as one that cannot be told; entries that were never flushed do not.
- 2026-12-25: "Not a directory" and "not a regular file" are exit code 6, not 2, if nobody can verify the very inode that says so,
  as `list` asks. Damage elsewhere in the image leaves them 2: `cat` of a folder is a mistake, whatever data is lost.
- 2026-12-25: The superblocks are read again once for an open, and what is needed of them is kept: a layout can claim 61 copies of
  32 MiB, and what is lost is asked for each file of an export.
- 2026-12-25: `bcm list` names each entry whose inode nobody can verify, by what `export` asks too: the nodes that lead to the
  inode, and damage that is tied to no file. It prints the line all the same. That is one more look at those nodes for each entry,
  on a sound image too: a cheaper test first could miss a node whose damage is seen only when it is read.
- 2026-12-25: A path that is not found gives exit code 6 if anything a path is looked up through is known to be damaged,
  anywhere in the image: the four btrees of names, inodes, subvolumes and snapshots, the journal or the superblock. Whether it is
  the very node is not asked: a wrong 6 on a damaged image costs less than a wrong 5. Damage to the data alone leaves it 5.
- 2026-12-25: `bcm` compares the copies of a superblock only if that has no checksum: with one, `fs/` refuses a damaged copy
  itself. Copies that differ make every file of an export "not verified", so one changed bit in one copy is enough for
  an export to skip every file, and `--rescue` saves them: the fields hold what all times and sizes are counted
  in. Each copy is read through `fs/`'s own option `sb`, so no upstream file changes ([G37](../gaps.md)).
- 2026-12-25: `hostile.py` is a program of its own beside `check.py`, whose reader and bundle it uses, and an option of `check.sh`:
  it judges by other rules, and needs nothing built or recorded that is not there. A copy is compared with the image and its
  changed bits after every run of `bcm`, not hashed: that is quicker, and says the same.
- 2026-12-25: What a damaged image leaves undecided is counted by its cause and printed, not taken for right in silence. An older
  state is allowed only where a journal is read and the damage lies in it, by the superblock's own list of its buckets.
- 2026-12-25: The memory of `bcm` in the image checks is what it holds (`ru_maxrss`, and `ps` while it runs), 2 GiB at most. No
  `RLIMIT_AS`: the engine reserves gigabytes of address space.
- 2026-12-25: The lies in the tests of `check.py` are named steps, not Python code that the stand-in runs: SonarCloud was right
  that code out of a data file is bad style. Three of its rules are off for `check.py` alone (`sonar-project.properties`): it is a
  developer's tool that opens the paths given to it, and rule 2.4 fixes its folder below `/var/tmp`.
- 2026-12-25: The damage for `trust.rs` is in four copies of one healthy image, many cases in one: each more image costs every
  Mac a listing, two exports and some reads. The row's differences are lines of `expected.tsv`, not code.
- 2026-12-25: A file whose length was being changed counts as damaged after a clean shutdown too: the key says that the change
  is not finished, whatever the superblock says.
- 2026-12-25: The profile of goal 2 is all of `windi-full` with two more rows, `bundle.sh full`: `main` runs it on four Macs, a test
  branch `small`. It costs half as much again as `small` ([works](../works.md)) and adds lz4, gzip, large folders and many snapshots.
- 2026-12-25: A `.DS_Store` that is in the target does not end an export, as any other file does: Finder makes one as soon as the
  folder is opened. It stays, as it can hold the user's own comments, and the image's is named as left out, exit code 7.
- 2026-12-25: `bcm export --rescue` alone looks for each good file in the target: one whose name the target does not take, or holds
  for another's, is named again with exit code 7, and those that are not there are counted, exit code 0, as a rescue into a
  folder of its own is no error. "There is nothing to rescue" is said only if all good files are there.
- 2026-12-25: `bcm export` holds each entry with its own name and the number of its directory, not with its path, and at most 4 GiB
  of them: a deep or invented tree must not take all memory of a Mac, and a real one of some millions of files still goes
  through ([G23](../gaps.md)). The names beside a file are read from the image again when they are needed.
- 2026-12-25: All of `bcm`'s stderr goes through a pipe and a thread of its own that escapes control characters: the engine writes
  its log straight to stderr, with names as the image has them, and has no place to step in without a patch. A panic is let out
  first; what is still in the pipe when a signal kills `bcm` is lost.
- 2026-12-25: A file whose count of data does not match its extents, on an image with no other sign of damage, is copied with a
  note that names it, exit code 0: on such an image the count alone can be wrong, and an error would call good files bad
  ([G22](../gaps.md)). `cat` says the same. On an image known to be damaged the file counts as damaged, as before.
- 2026-12-25: `bcm export` closes every file with a checked `close()` before it gets its name: a share on a network tells
  there that it is full. For files over 1 MiB it also waits with a plain `fsync()`, not `sync_all()`, which on macOS empties
  the disk's own cache too (`F_FULLFSYNC`). Small files are not waited for: that costs a trip to the disk for each
  ([G21](../gaps.md)). `close()` comes from `nix` (MIT), which the engine's lockfile has: `rustix` has it only as `unsafe`.
- 2026-12-25: Every exported file, however small, is written as `NAME.incomplete` and renamed when it is whole, at the price of
  a rename each: a killed export must not leave a short `photo.jpg`. Where the target takes no such name the part is
  `bcm-1.tmp`, which never stays; so nothing is written under its own name any more, and nothing is read twice.
- 2026-12-25: The test images are made in CI's Linux engine job, which has the engine built already, and the Macs check them
  with the `bcm` that `test-macos.sh` built. All rows run on every Mac until a run shows that the time matters.
- 2026-12-25: What a Mac's volume does is written down by hand and tried, not found out and accepted: a wrong guess fails.
- 2026-12-25: `bcm version` gets its commit from the build scripts (`name_commit` in `scripts/lib.sh`). There is no
  `build.rs` that asks git: a build by hand says "commit unknown", which is true enough.
- 2026-12-25: At the passphrase prompt Ctrl-C and Ctrl-\ end the line instead of sending their signal; `prompt.rs` turns
  the echo back on and then sends it itself. A signal handler would have been the whole process's.
- 2026-12-25: `O_NONBLOCK` stays set on an open disk: its driver ignores the flag, and clearing it returns an error.
- 2026-12-25: A folder whose own inode lies in a damaged node gets its mode and time all the same, and is named as not
  verified: leaving them out would also lose those of many sound folders.
- 2026-12-25: An entry and its inode that disagree on the kind are damage like a wrong entry, by the rule of the engine's
  `__check_dirent_target()`; an entry for a subvolume also has to lead to a folder.
- 2026-12-24: `bcm export` keeps at most 32 directories open and opens the others again from the top; macOS allows 256 files.
- 2026-12-24: Whether two names of an image are one in the target is not computed: when a create says "exists", device and
  inode tell whether this export made what is there. So the rules of each file system are its own business.
- 2026-12-24: A link's target is one more thing a target can refuse; it counts as a refused name, exit code 7.
- 2026-12-24: An image argument that is the path of something is taken whole, also with a `:` in it; only else is it a list.
- 2026-12-24: An entry of a directory is right only if its inode names it back (`trust.rs`), by the rules of the engine's
  own fsck in `fs/posix/`: `check_inode_dirent_inode()`, `check_dirent_inode_dirent()`, `__check_dirent_target()`. A file
  with several names remembers one: another is right if the remembered one leads to the same inode. `list` and `cat`
  refuse what a wrong entry leads to; `export` takes a folder's contents by its right entry, and by a wrong one only as
  not verified.
- 2026-12-24: A file with an unfinished truncate, insert or collapse in the `logged_ops` btree counts as damaged; an
  operation that only has to be forgotten does not. That btree matters for all files if the filesystem was not shut
  down cleanly. At most 65536 such files are kept; past that no other is verified.
- 2026-12-24: A symlink's target is an error if it is empty, shorter than its inode says, or holds a NUL. A single NUL
  that ends it is accepted and left out: a lost extent reads as zeroes throughout, so none hides behind that one.
- 2026-12-24: A folder with something against its entry is exported without its mode and time, as the user's alone: its
  inode may be another folder's. A special file with a wrong entry is an error, not only one of a kind left out.
- 2026-12-24: A read of a disk that failed since the open is damage (exit 6), also if another copy was good. What the
  superblock on the disk counted before is history.
- 2026-12-25: For the test images Ubuntu's libblkid is replaced by a pinned one built from source, as `androidbcachefs`
  does. `format --force` would skip the version check too, but it is an option for wiping, and the generator does not pass it.
- 2026-12-25: The image check hashes every image after every single run of `bcm`, so a write is pinned to its command.
- 2026-12-24: The reader is called `bcm` for now, after `winbcachefs`'s `bcw`; `scripts/import-reader.sh --name` changes it.
- 2026-12-24: `crates/` is one workspace with one lockfile, at the engine's versions. clippy is in `lint.sh`, so the quick
  checks need the engine clone.
- 2026-12-25: `heavy.sh` kills a process that uses more than 6 GiB of memory of its own, so that the computer stays usable.
  Not `ulimit -d`: it counts what is reserved, and the engine reserves 256 MiB for each thread, so `bcachefs format` died.
- 2026-12-24: The Mac tests run one at a time under a time limit, so that a hang or a crash has a name; Linux runs them
  in parallel.
- 2026-12-24: `heavy.sh` goes on without `ionice`: some containers have no disk priorities.
- 2026-12-24: actionlint is part of `lint.sh`; Ubuntu packages are listed once, in `scripts/apt-packages.txt`.
- 2026-12-24: The errno table is built into the errno crate, where the raw conversions are, by `#[path]` as the futex
  crate does it. Its numbers are written out, so Linux tests it; the Mac test build compares each with `libc`'s at
  compile time, so a wrong number stops `scripts/build-macos.sh` without a Mac.
- 2026-12-24: macOS errors without a namesake on Linux: `ENOTSUP` is `EOPNOTSUPP`, `ENOATTR` `ENODATA`, `EPROCLIM`
  `EAGAIN`, `EFTYPE` `EINVAL`, `EAUTH` and `ENEEDAUTH` `EACCES`, the four for programs that cannot run `ENOEXEC`,
  `EQFULL` `ENOBUFS`, `ENOTCAPABLE` `EPERM`. RPC's five, `ENOPOLICY`, `EPWROFF`, `EDEVERR` and unknown numbers are
  `EIO`: `ENOPOLICY` is not `ENOENT`, which the engine takes for a normal "not there".
- 2026-12-22: New dependencies, macOS only (and in Linux's test build): `miniz_oxide` 0.8 (MIT OR Zlib OR Apache-2.0)
  for zlib, `ruzstd` 0.9 (MIT) for zstd. The same as `winbcachefs`; no C library to build for a Mac.
- 2026-12-22: `io-uring`, `linux-keyutils`, `owo-colors` and `log` are dependencies of every system but macOS now:
  the macOS layer uses none of them.
- 2026-12-22: `scripts/build-macos.sh` builds for macOS 14.4, the first with the futex calls, and compiles the tests
  with `true` as the linker, so that they cannot rot before there is a Mac.
- 2026-12-22: Time that stops during sleep is `CLOCK_UPTIME_RAW` through `clock_gettime`: the `libc` crate lacks
  `clock_gettime_nsec_np`. It is the clock the futex timeouts count by too.
- 2026-12-22: An image file has 512-byte sectors; a raw disk's come from its driver.
- 2026-12-22: `sysinfo` counts macOS's file cache as free memory and shows no swap: macOS leaves little unused and
  swaps early, and the engine's shrinkers would take either for a shortage.
- 2026-12-22: Modules of the macOS layer that name nothing of macOS are also built into Linux's tests
  (`portable.rs`, three lines in `fs/mod.rs`): without a Mac nothing else would run them.
- 2026-12-22: `winbcachefs`'s patch 0003 (percpu slots given back without the lock) is not taken. It answers
  Windows killing the other threads before the last one's destructors run; `exit()` on macOS, as on Linux, runs
  them with the other threads alive, so the lock's holder still releases it. Take it if a Mac hangs at exit.
- 2026-12-22: Patch 0002 is taken whole, though macOS needs only its `reserve()`; `commit()` does nothing there
  or on Linux. Splitting it would only make the siblings' copies differ.
- 2026-12-22: `scripts/lint.sh` fails once there is a Rust file, so that rustfmt and clippy cannot be forgotten.
- 2026-12-22: Engine work happens only on the clone's branch `macos`, and the scripts refuse anything else. In
  the sibling's scripts a detached HEAD at the pin would reset the branch and lose its commits.
- 2026-12-22: The patch scripts ignore the user's git settings, except for the download and the identity, so
  that patches come out the same on every machine.
- 2026-12-22: Export does not empty `patches/` by itself: a clone without commits more likely means the series
  was never applied. To drop the whole series, `git rm` it.
- 2026-12-22: The upstream pin starts at 66f0d49, the siblings' pin, because the spike ran on it.
- 2026-12-22: The documents follow `androidbcachefs`'s leaner set, not `winbcachefs`'s generated scorecard:
  less upkeep per session.
- 2026-12-22: Briefs are not kept as files; results go to the documents and the devlog, so no old brief can
  mislead a later session.
