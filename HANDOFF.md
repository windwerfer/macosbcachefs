# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- Goal 0 is finished. Goal 1: the macOS layer (`patches/`, 14) runs on real Macs and is reviewed; the points are fixed.
- Goal 2: the reader `bcm` is on `main`: show-super, list, cat, export to a Mac's disk, damage checks. It is reviewed and the
  points are fixed; it passed its tests and 22 real images on Linux, macOS 15 Intel and macOS 26 Apple Silicon
  ([works](docs/works.md)). Open gates: see [ROADMAP](ROADMAP.md).
- `damaged-images` (here) and `trust-rows` (in a worktree of `bcachefs-test-images`, not pushed): five more images, with the
  damage that `trust.rs` looks for. All passed with the reader from before its review; with the present one they still
  have to run: `scripts/images/bundle.sh small --export`, then each check switched off once.
- `check-tidy` (on top of `damaged-images`): the points of SonarCloud's first scan of `main`, all in the scripts that check the
  images; `scripts/images/test-check.sh` has still to pass on its last commit, "WIP".
- `main` was pushed at b20c1fa: `quality.yml` run 51735336155 passed; of `ci.yml` run 51735336081 the Linux jobs passed, the four
  Macs were still running. SonarCloud's gate is red until `check-tidy` is in (ten points in test scripts, coverage 79.2 %).
- What a worker compiles runs on the cloud computer: push its branch as `cloud/NAME` (a `test/` branch first), give the job.

## Exact next step
1. Read `ci.yml` run 51735336081 and record it in works.md.
2. Read the two local runs: `/var/tmp/macbcachefs/tmp/trust-bundle.log` with `/var/tmp/macbcachefs/mutants/*.log` (each check
   switched off once: all six have to turn red), and `test-check.sh` on `check-tidy`; if none is there, run them again.
3. Merge `check-tidy` into `damaged-images`. The generator's commit goes to GitHub (ask the owner), then the pin in
   `TEST_IMAGES`, in the same push as the merge into `main`. Then look at SonarCloud again.
4. The open gates of goal 2: choose the profile, images with flipped bits, a release build.
5. The RCU stress test on Apple Silicon (G19).

## Open questions to the owner
1. The program's name: `bcm`, as proposed?
2. May the new damaged images go to the public `bcachefs-test-images`?
3. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
