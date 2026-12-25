# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- `main` on GitHub is b20c1fa: goals 0 and 1, and the reader `bcm` of goal 2. `ci.yml` run 51735336081 passed on four kinds of Mac,
  `quality.yml` too; SonarCloud's gate is red for points in test scripts, which `hostile-images` settles.
- `goal2` (2d6b72c, ahead of `main`): the RCU's own tests in the Mac's build, a guard for that, `test-macos.sh --stress`, all test
  images for `main`. Compiled for both Macs, not run on one.
- `hostile-images` (a5e1b63, holds `damaged-images`, and `goal2` but for its last commit): the images with chosen damage (27 rows
  passed), `check.sh --hostile` for random damage, the points of SonarCloud. Needs the generator's commit on GitHub.
- `nfs-trial` (db0147e, on `goal2`): the first experiment of goal 3, `bcm mount` over NFS. Never compiled.
- `rcu-both`, not for `main`: the stress test on one Apple Silicon Mac, first without a fence. It is pushed as `stress/rcu-both`; the
  runs before it found no free computer.
- What a worker compiles runs on the cloud computer: push its branch as `cloud/NAME` (a `test/` branch first), give the job.

## Exact next step
1. Read the cloud's reports: job 15 (random damage in bulk at aee9a11; four failures in the row `unclean` so far: check first
   whether the state read there is a newer one than the recorded truth, with right contents), then job 16 (`nfs-trial` and
   `hostile-images` compiled).
2. Read the run of `stress/rcu-both` and close G19, or push it again if no computer was free.
3. `goal2` as `test/goal2` on two Macs once, then `main`; look at the first run with all test images.
4. The generator's commit to GitHub (ask the owner), the pin in `TEST_IMAGES`, then `hostile-images` into `main`.
5. `nfs-trial`: fix what the compiler says, then once as `mount/nfs` on one Mac. After it the FSKit experiment.

## Open questions to the owner
1. The program's name: `bcm`, as proposed?
2. May the new damaged images go to the public `bcachefs-test-images`?
3. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
4. May the mount trial use `sudo` on GitHub's Mac, to try the refusal of another user (G36 on `nfs-trial`)?
