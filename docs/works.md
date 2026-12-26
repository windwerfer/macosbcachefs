# What is proved

Only what ran, with command, machine and date.

## All test images on four Macs (2026-12-26)

GitHub's computers, `ci.yml` run 51867034177 at 012cf90, **macOS 15.8.3 and 26.7.3, each on Intel and on Apple Silicon**, debug builds, the same on
all four: `scripts/test-macos.sh` passed, and `scripts/images/check.sh` on the full bundle: 38 rows, 676 runs of `bcm`, no failure.
`quality.yml` run 51867034167 passed too.

## The journal's rare cases, on Linux (2026-12-26)

The cloud computer, Linux x86_64, at cb224ef (cloud job 26): `scripts/test-reader.sh` (246 tests, compiled for both Macs) and `scripts/check-all.sh`
passed; the full bundle with `--export`: 38 rows, 676 runs, no failure; `check.sh --hostile --wide --seeds 2`, release build: 1536 damaged copies,
no failure, the same counts as at 4676a8d below.

**No gain measured** by the search that ends early ([G55](gaps.md)): 0.378 s against 0.368 s, median of five, on a new image with 4096 buckets, most of
them never written, where every bucket is still looked at. A full journal and a hard disk are not measured, and none of this ran on a Mac.

## Random damage and the journal, on Linux (2026-12-26)

The cloud computer, Linux x86_64, `bcm` at 4676a8d, debug build unless said otherwise (cloud job 23):

- **`scripts/images/check.sh BUNDLE --hostile --wide --seeds 2 --jobs 3`:** 1536 damaged copies, 10556 runs of `bcm`, no failure. Damage said 626,
  refused 395, right 508, undecided 7; at most 43 MiB of memory. The 24 copies that failed at aee9a11 are right now.
  A release build gave the same counts, no failure (exit 0).
- **The full bundle with `--export`:** 38 rows, 676 runs, no failure; no disk that was shut down is called anything else.
- **The newest flush damaged,** five copies: one flush back, the note, exit 0, and the summary of `bcm export` repeats it.
- **A journal of 4096 buckets,** `bcm list -R`, release build, median of five: 0.387 s, before the look at every bucket (d255ea8) 0.242 s. The
  image file was sparse, most buckets holes: it says nothing about a hard disk ([G55](gaps.md)).

## Damaged disks and what the journal lost, on real Macs (2026-12-25)

GitHub's computers, `ci.yml` run 51858732451 at 26ace92 (branch `test/hostile-images`), **macOS 15.8.3 on Intel and macOS 26.7.3 on Apple
Silicon**, debug builds: `scripts/test-macos.sh` passed, and `scripts/images/check.sh` on the small bundle: 27 rows, 509 runs of `bcm` on each, no
failure. Among the rows are damaged folders, files and subvolumes, and disks not shut down. On Linux in the same run `build-linux.sh`,
`test-reader.sh` (239 tests), `check-all.sh` and the small bundle passed.

**Not proved:** random damage (`check.sh --hostile`) on a Mac, the full bundle with this state of `bcm` on a Mac, a journal of more than 32
buckets that `fs/` wrote ([G52](gaps.md)).

## All test images on Intel Macs (2026-12-25)

GitHub's computers, `ci.yml` run 51814138497 at 23d1055, **macOS 15.8.3 and 26.7.3, both Intel**, debug builds, the same on both:
`scripts/test-macos.sh` passed, and `scripts/images/check.sh` with export on the full bundle: 33 rows, 576 runs of `bcm`, no failure.

**Not proved:** the full bundle on Apple Silicon. GitHub had no such computer free, so its two jobs never started; the 22 rows of the
small bundle passed there (next section).

## The fixes for damaged images and the RCU's tests on real Macs (2026-12-25)

GitHub's computers, `ci.yml` run 51810876630 at 2f6fd16, `patches/0001` to `0023`, **macOS 15.8.3 on Intel and macOS 26.7.3 on
Apple Silicon**, debug builds, the same on both:

- **`scripts/test-macos.sh`**: exit 0; errno 5, futex 8, engine library 179 (7 of them the RCU's own), `bcm` 170, `read_only` 4,
  `stderr` 1, `bcm-core` 22.
- **`scripts/images/check.sh`** with export: exit 0, 22 rows, 409 runs of `bcm`, no failure.
- **On Linux in the same run**: `build-linux.sh` (engine library 169, `bcachefs` 69), `test-reader.sh`, `check-all.sh` and
  `bundle.sh small --export` passed.

## The RCU under stress on Apple Silicon (2026-12-25)

GitHub's computer, macOS 26.7.3, arm64, release build, `stress.yml` run 51782408692, the engine as at 947bc8c,
`scripts/test-macos.sh --stress`:

- **Without the memory fence** the test failed after 1.27 s: "a reader found a retired object". So it can see the mistake.
- **As it is** it passed, 800 s.

## All test images, debug and release build, on Linux (2026-12-25)

A cloud computer, Ubuntu 24.04, 4 processors, at b20c1fa:

- **`scripts/images/bundle.sh full --export`**: exit 0 at the first run, 33 rows, 576 runs of `bcm`, no failure; 557 s, 241 s of
  them for the check. The bundle has 57 MB. `scripts/images/check.sh` on it: exit 0, 210 s.
- **A release build of `bcm`** on the same bundle: exit 0, the same results, 170 s. It has 8.5 MB, stripped 6.3 MB.
- `bcm` used at most about 37 MiB (debug) and 24 MiB (release), read every 50 ms.

## Damaged copies in bulk (2026-12-25): 24 of 1536 fail

A cloud computer, Ubuntu 24.04, at aee9a11, all 23 readable rows of the full bundle, `scripts/images/check.sh --hostile` with
`--wide --seeds 2`: 10556 runs of `bcm`, debug build 1406 s, release build 719 s, **exit 1 both times**, the same 24 variants. No
hang, no changed image, at most 43 MiB of memory. Right 571, damage said 545, refused 396, failed 24, of four causes:

- **A crash of the engine** in a debug build, `fs/alloc/buckets.rs:1032`, one variant: a first bucket past the last. `patches/0015`,
  not in that commit, is for this; not run again yet.
- **18 variants of the old empty images** (the crash is one of them): their superblock has no checksum, so `show-super` shows a
  changed field as right.
- **Exit code 5 instead of 6** from `cat`, two variants of `snapshots-deep`: "no such file", though the image is known to be damaged.
- **A folder's time from another state, not named** by `export`, four variants of `unclean`; a5e1b63, later, names such folders.

One variant of `encrypted-big-dir` was "damage said" in one run and "right" in the other; it could not be repeated.

## Damaged copies of the test images (2026-12-25)

The Linux dev container, lowest priority, debug build at 08e8274, a bundle made there; `scripts/images/hostile.py` as first
committed (08f37dd), one variant at a time, 32 for each image file:

| Row | Variants | Refused | Damage said | All right | Not decided | Runs of `bcm` | Time |
|---|---|---|---|---|---|---|---|
| `trust` | 32 | 8 | 7 | 17 | 0 | 230 | 197 s |
| `unclean` | 32 | 8 | 5 | 18 | 1 | 230 | 75 s |
| `multi-2dev` | 64 | 16 | 42 | 6 | 0 | 490 | 159 s |

No crash, hang or changed image, no wrong answer by the rules of that commit, at most 32 MiB of memory. The rule for an older state
is stricter since: the one not decided counts as a failure if an entry that is not right was exported without a word. That
variant was not run again. **Not proved** by this: the other rows, other seeds, a Mac, a release build.

## Images with damage made for the reader's checks (2026-12-25)

The Linux dev container, debug build, at 1610f2b, images made there by `bcachefs-test-images` at 65a0461:

- **`scripts/images/bundle.sh small --export`**: exit 0, 27 rows, 509 runs of `bcm`, no failure at the first try;
  `scripts/images/test-check.sh` passed, and the fixture's own tests, 13 and 8.
- **Each check of `bcm` switched off, one at a time,** then `check.py check-bundle` on the five rows of `trust`: red without the
  check of wrong entries, of the remembered name, of the kind, of changes cut off, and of a link's target.
- **One stayed green:** a folder whose own inode is in the damaged node was not named, and no test noticed. The
  comparison of what an export names was added for that ([test images](test-images.md)). With it that program is red on
  `damaged-inodes` only, export and rescue, and the unchanged one is green on all 27 rows,
  509 runs.
## `main` on four kinds of Mac (2026-12-25)

GitHub's computers, `ci.yml` run 51735336081 at b20c1fa, **macOS 15.8.3 and 26.7.3, each on Intel and on Apple Silicon**, debug
builds, the same on all four: `scripts/test-macos.sh` with 381 tests, none failed, and `scripts/images/check.sh` with export, 22
rows, 409 runs of `bcm`, no failure. The first run on macOS 26 Intel and macOS 15 Apple Silicon.

## The damaged images with the reader after its review (2026-12-25)

The Linux dev container, `damaged-images` at 250bbb6, two processors:

- **`scripts/images/bundle.sh small --export`** with the profile `trust`: exit 0, 27 rows, 509 runs of `bcm`, no failure.
- **Each of six checks of `bcm` switched off once,** the five rows of `trust` checked: every time red. They are a wrong entry, a
  name an inode remembers, a type, a file that was cut off, a link's target, and the folders of a damaged node.
- **`scripts/images/test-check.sh`** at b6a26fb, the stand-in with named steps: exit 0.

## The reader after its review, on real Macs (2026-12-25)
GitHub's computers, `ci.yml` run 51732435204 at 6759e12, **macOS 15.8.3 on Intel and macOS 26.7.3 on Apple Silicon**, debug
builds, the same on both:
- **`scripts/test-macos.sh`**: exit 0; errno 5, futex 8, engine library 171, `bcm` 170, `read_only` 4, `stderr` 1, `bcm-core` 22.
- **`scripts/images/check.sh`** with export: exit 0, 22 rows, 409 runs of `bcm`; wrong answers 0, crashes 0, hangs 0, changed
  images 0.
## The reader after its review, on Linux (2026-12-25)
A cloud computer, Ubuntu 24.04, 4 processors, at d9d40db:
- **`scripts/test-reader.sh`**: exit 0; `bcm` 170 tests, `read_only` 4, `stderr` 1 (20 of 20 times), `bcm-core` 22; compiled for
  both Macs. `cargo audit` and `cargo deny` pass with the new `nix`. clippy refused one function as too long; split since.
- **`scripts/images/bundle.sh small --export`**: exit 0, 22 rows, 409 runs, no failure.
- **What it costs that a file gets its name only when whole,** release builds, 20,020 files, 1.13 GB, median of three: 7.84 s
  instead of 7.13 s; with the `sync` after it 8.00 s instead of 7.90 s. Largest memory 38 MiB instead of 51 MiB.

## The futex test that hung (2026-12-25)

A cloud computer, Ubuntu 24.04, 4 processors, at 0590d63, `turns_lose_no_wake` alone, its old form and the present one:

- **As they are, 3000 runs each,** half of them at the lowest priority on a busy machine: the old one hung once, the new one
  never. **With 100 microseconds between load and use, 20 runs each:** the old one hung 14 times, the new one never.
- **All 15 hangs were the test's fault:** the word was at its last value, 20000, and the thread waited on 20000. None waited
  on an older value, which a lost wake would show.
- **The time limit:** with `TEST_LIMIT=5` the hanging test program was stopped, exit 101, no process left.
- At the same commit `build-linux.sh`, `test-reader.sh`, `check-all.sh` and `images/bundle.sh small --export` (22 rows, 409
  runs) passed.

## Real images on Macs (2026-12-25)

GitHub's computers, `ci.yml` run 51692872543 at 2e8e135, **macOS 15.8.3 on Intel and macOS 26.7.3 on Apple Silicon**, debug
builds, the same on both:

- **`scripts/images/check.sh`** with export, on the images made on Linux in the same run: exit 0, 22 rows, 409 runs of `bcm`;
  wrong answers 0, crashes 0, hangs 0, changed images 0. 139 s on Intel, 77 s on Apple Silicon.
- **`scripts/test-macos.sh`**: exit 0; errno 5, futex 8, engine library 171, `bcm` 150, `read_only` 2, `bcm-core` 21.
- **Their APFS volumes:** a name that is not UTF-8 is refused with EILSEQ, a link target of 4095 bytes with ENAMETOOLONG;
  `README` and `Readme` are one name, and so are the composed and the decomposed spelling of a letter.

## The reader's tests, with the macOS writer, on real Macs (2026-12-25)

GitHub's computers, `ci.yml` run 51689201194 at 5cfd4e8, debug builds linked with Apple's linker, `scripts/test-macos.sh`:

- **macOS 15.8.3, Intel, and macOS 26.7.3, Apple Silicon:** exit 0 on both; errno 5, futex 8, engine library 158, `bcm`
  150, `read_only` 2, `bcm-core` 21 passed, none failed or ignored. The tests of the writer wrote to the Macs' own disks.
- The same run on Linux: `scripts/build-linux.sh`, `scripts/test-reader.sh` and `scripts/check-all.sh` passed.

## The reader on real images (2026-12-25)

A cloud computer, Ubuntu 24.04, 4 processors, Rust 1.100.0, debug build, at 5cfd4e8, images made there by the pinned
`bcachefs-test-images` ([which](test-images.md)):

- **`scripts/images/bundle.sh small --export`**: exit 0, 22 rows, 402 runs of `bcm` (380 without export), 167 s. Wrong
  answers 0, crashes 0, hangs 0, changed images 0. Among the rows: compression, encryption, two devices, snapshots, a disk
  not shut down cleanly, symlinks, 7 images to refuse and 4 damaged ones.
- **`scripts/images/check.sh`** on that bundle, with export: exit 0, 22 rows, 402 runs, 126 s.
- **Unit tests** at 61361a3: `bcm` 150, `read_only` 2, `bcm-core` 21 passed; at 9914a81 86.38 % of the lines of `crates/`
  covered by them. `cargo audit` and `cargo deny` pass.

**Not proved** by this: damage made for the checks of `trust.rs`, and any image on a Mac; both have run since (above).

## The reader's tests and the RCU stress test on Linux (2026-12-24)

A cloud computer, Ubuntu 24.04, 4 processors, Rust 1.100.0:

- **RCU stress test** (`urcu_tests::stress`) at 0bc2e65: passed, 800 s each as a debug and as a `--release` build.
- **`scripts/test-reader.sh`** at 6af084a (since rebased, same `crates/` but for two libraries): exit 0; `bcm` 107 tests
  passed, `read_only` 2, `bcm-core` 25; compiled for both Macs. `scripts/check-all.sh` with rustfmt and clippy: exit 0.
- **`scripts/sonar-reports.sh`**: exit 0, 85.41 % of the lines of `crates/` covered, no clippy finding there. Lowest:
  `engine.rs` 19.59 %, `origin.rs` 31.25 %, `unlock.rs` 36.54 %; they need disk images.
- **`cargo deny`**: licences, bans and sources passed. It and `cargo audit` refused `ctutils` 0.4.2 and `rustix` 1.1.4;
  both were updated since, not checked again yet.

**On Macs** (GitHub, run 51669550224, older reader): 105 of 107 and, on Apple Silicon, 24 of 25 passed. One failure was a
test's path and is fixed; a name that APFS accepts and holes in files belong to the new writer.

## The macOS layer runs on real Macs (2026-12-24)

GitHub's computers, `ci.yml` run 51669181983 at 0bc2e65, and 51669550224 (a test branch with the same `patches/`), Rust
1.100.0, debug builds, linked with Apple's linker:

- **`scripts/test-macos.sh`** on macOS 15.8.3, Intel: exit 0; errno 5 tests passed, futex 8, engine library 158, none failed
  or ignored. On macOS 26, Intel: the job passed.
- **macOS 26.7.3, Apple Silicon:** the same three programs, 5, 8 and 158 passed. The job itself failed later, in tests of
  the reader that is not on `main` yet.
- **`scripts/build-linux.sh`** on Ubuntu 24.04: exit 0; errno 4, futex 8, engine library 162, `bcachefs` binary 58,
  documentation tests 7.
- This covers `patches/0001` to `0014`: the futex, clocks, start-up constructor, reads of image files, error numbers. The RCU was
  only used by the engine in these runs: its own tests were not in a Mac's build until later (corrected 2026-12-25).

**Not proved:** a raw disk, a passphrase at a terminal, macOS 15 on Apple Silicon (that job was
cancelled), the RCU stress test. Images have been read on Macs since ([above](#real-images-on-macs-2026-12-25)).

## The tests of the check on real images (2026-12-25)

What the check found with `bcm` is [above](#real-images-on-macs-2026-12-25). In the Linux dev container,
Python 3.13.5:

- **`scripts/images/test-check.sh`:** exit 0, 11 tests. A stand-in for `bcm` that tells the truth passes on 13 rows, with
  and without `--export`; each of 41 wrong answers and 17 wrong exports is found and named, and so are a hang, an
  output without end, and bundles that are damaged, incomplete or of another generator.
  Later the same day 15 tests, exit 0: also a check left out, and each wrong guess about a Mac's volume.
- **`check.py check-bundle` on the 22 rows of the small bundle:** exit 0, 384 runs, every image unchanged after each. The
  images were made by `winbcachefs`'s `bcachefs` and read by its reader `bcw`, built at our pin 66f0d49, so this shows that
  the check agrees with a right reader, and nothing about `bcm`. That reader's export fails it on the six readable rows
  tried, as it should: it sets no modes and writes no links.

**Not proved** by this: Python 3.9. `bundle.sh` and `check.sh` have run since, on Linux and on Macs.

## Taking the sibling's changes to the reader (2026-12-24)

In the Linux dev container, git 2.56.1, `scripts/import-reader.sh` in a scratch clone, from `winbcachefs` d3ee0f7:

- To a later commit on a branch, with `--any-branch`: both changed files merged without a conflict, exit 0;
  without the option refused, exit 1.
- With a line of ours changed in the same place: one conflict, marked and named, the other file merged, exit 1.
- To a commit with a new file: refused with nothing changed; done once `crates/ORIGIN` names the file.
- After `--name bcx` no `bcm` is left in `crates/`, rustfmt has no complaint, and the same merge works.

**Not proved:** that a merged or renamed tree builds.

## The fixes for damaged images (2026-12-25)

In the Linux dev container, pin 66f0d49, `patches/0004` in its new form and `0015` to `0023`, taken from the siblings
(origin in each patch):

- **They apply:** 23 patches; a second `scripts/apply-patches.sh` says "already applied", and an export changes nothing.
- **`scripts/build-linux.sh`** (2026-12-25, Rust 1.100.0): exit 0; errno 4, futex 8, engine library 169, `bcachefs` 69 (58
  without these patches), documentation tests 7 passed. **`scripts/build-macos.sh`**: exit 0, compiled for both Macs.

Run on Macs since ([above](#the-fixes-for-damaged-images-and-the-rcus-tests-on-real-macs-2026-12-25)).

## The errno table (2026-12-24): built and run since, see above with the engine

In the Linux dev container, Rust 1.100.0, `patches/0014`: the table's four portable tests pass, compiled with a bare
`rustc` against Linux's numbers from `linux-raw-sys`. `scripts/build-macos.sh` and `scripts/build-linux.sh` have not run
on this patch: they wait for the shared lock. So the comparison with `libc`'s macOS numbers has not run either.

## The macOS layer compiles, and its portable parts work on Linux (2026-12-22)

In the Linux dev container, Rust 1.100.0, pin 66f0d49, debug builds, `patches/0001` to `0013`:

- **`scripts/build-macos.sh`:** exit 0. The engine library, and its tests and the futex crate's, compile for
  `x86_64-apple-darwin` and `aarch64-apple-darwin`, for macOS 14.4.
- **`scripts/build-linux.sh`:** exit 0. Engine library 161 tests passed (142 before, 19 of them the macOS layer's),
  futex 8, `bcachefs` binary 58, documentation tests 7.
- **What the portable tests cover:** RCU; the three decompressors, also against liblz4, zlib and libzstd up to 2 MiB;
  reads over real files, past 4 GiB, past the end, and with 4096-byte blocks; the futex crate over Linux's futex. The
  RCU stress test (800 seconds, ignored by default) was not run.
- **Undefined symbols:** a one-time link of the engine's test program for both architectures, with the
  toolchain's `rust-lld` against the list of macOS's `libSystem` symbols that Zig ships (`libSystem.tbd`), left no symbol
  open; `libiconv`, which Rust's std asks for, was a stand-in file. `llvm-nm -u` on the libraries themselves shows 18 C
  symbols each: 17 are in that list, `rust_eh_personality` is Rust's own. The start-up constructor is in both programs.
  All this was before one last change to `blkdev.rs` (it looks at a path before opening it); after it only the
  x86_64 link was repeated, exit 0.
- **Clone:** made anew by `scripts/apply-patches.sh` it has the same tree, and an export changes nothing.

**Not proved:** anything at run time on a Mac: the futex calls, the disk ioctls and raw disk reads, the constructor,
the prompt, the numbers from `sysctl`. The tests for these compile and wait for a Mac. Apple's own linker was not used.

## The first engine patches on Linux (2026-12-22)

In the Linux dev container, Rust 1.100.0, pin 66f0d49, debug build. `patches/0001` to `0004` are `winbcachefs`'s
0001, 0002, 0004 and 0005.

- **Build and tests:** plain upstream, by the two commands in `scripts/build-linux.sh`, then the patched tree, by
  the script: exit 0 each. Engine library 141 tests passed, then 142; `bcachefs` binary 58, then 58; documentation
  tests 7, then 7. The same 6 are ignored by upstream. The one difference is the new test of `0004`.
- **`0004` lets `validate()` report the section:** with the change taken out, its test `section_past_the_end` panics at `fs/sb/io.rs:360`.
- **`0003` allocates and frees at one layout:** a scratch `bcachefs` with an allocator that compares the layout at each free, on
  `winbcachefs`'s `unclean` image, running `list_journal -a`, `list -b inodes`, `list -b extents` and `fsck -n`: 8
  mismatches per command without the patches (allocated at alignment 4096, freed at 8), none with them. The
  rest of the output, and that of `show-super`, is identical; the image's sha256 did not change.

**Not proved:** the patched engine on a Mac, mounting, writing, and a release build.

## The checks (2026-12-22)

In the Linux dev container: `scripts/check-all.sh` exits 0. With a broken link and a shell file that breaks
the rules added, it ran both checks, named both and exited 1. `scripts/lint.sh` refuses a download with the
wrong checksum, and fails as soon as there is Rust code it does not check.

## Rebuilding the engine clone (2026-12-22)

In the Linux dev container, git 2.56.1, pin 66f0d49, at first without patches:

- `scripts/apply-patches.sh` without a clone, then again: exit 0 each; the clone is clean, on branch
  `macos`, at the sha in `UPSTREAM`.
- With a temporary commit (text, CRLF and binary files): `scripts/export-patches.sh` wrote one patch;
  removing the clone and applying gave the same tree and message; a second export left `patches/`
  byte-identical.
- Apply refused an unexported commit. Both refused a dirty clone, a detached HEAD, a clone not on the pin
  and a broken clone. Export refused a merge commit, and a clone without commits while `patches/` has some.

- With the four engine patches: removing the clone and applying gave the same tree, exit 0; a second apply said
  "already applied"; an export left `patches/` unchanged.

**Not proved:** any of this on a Mac.

## The engine compiles for both Mac architectures (spike, 2026-12-21 and 2026-12-22)

In the Linux dev container, Rust 1.100.0, on `winbcachefs`'s patched tree (upstream 66f0d49, the
patch series of its commit `70ed7d9`) with a throwaway `os/macos_user` of about 520 lines:

- `cargo check -p bcachefs-kernel --target aarch64-apple-darwin`: exit 0.
- `cargo build -p bcachefs-kernel` for `aarch64-apple-darwin` and `x86_64-apple-darwin`: exit 0 each.
- The undefined C symbols of both libraries (`llvm-nm -u`) were looked through by eye: all are functions
  macOS is known to have.

**Not proved:** linking, and running anything on a Mac. The spike's code was not kept; goal 1 writes it
properly.
