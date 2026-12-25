# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- Goal 0 is finished. Goal 1: the macOS layer (`patches/`, 14) runs on real Macs and is reviewed; the points are fixed.
- Goal 2 is on branch `goal2` (not on `main` yet), with what it proved in its `docs/works.md`: the reader `bcm`, its export to a
  Mac's disk, damage checks, 22 real test images, quality checks. Everything passed on Linux, and on macOS 15 Intel with
  the images; the Apple Silicon job of `ci.yml` run 51692872543 (`test/goal2`, 2e8e135) was still queued.
- `damaged-images` (here) and `trust-rows` (in a worktree of `bcachefs-test-images`, not pushed): images with the damage
  that `trust.rs` looks for. Cut off in the middle; ends in a commit "WIP", nothing built or reviewed.
- What a worker compiles runs on the cloud computer: push its branch as `cloud/NAME` (a `test/` branch first), give the job.

## Exact next step
1. Read run 51692872543. If macos-26 passed: record it, merge `main` into `goal2`, fast-forward `main` to it, push once, look
   at `ci.yml` on four Macs, at `quality.yml` and at SonarCloud. G18 closes then.
2. A worker finishes the damaged images; then the generator's commit goes to GitHub (ask the owner), then the pin.
3. The owner sets the secret `SONAR_TOKEN` and switches SonarCloud's Automatic Analysis off.
4. A review of the reader by somebody who wrote none of it. Then goal 2's gates in ROADMAP, one by one.
5. The RCU stress test on Apple Silicon (G19).

## Open questions to the owner
1. The program's name: `bcm`, as proposed?
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
