# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- Goal 0 is finished. Goal 1: the macOS layer (`patches/`, 14) passes its tests on real Macs, Intel and Apple Silicon
  ([works](docs/works.md)). A review by somebody who wrote none of it is still missing.
- Goal 2 is being written on branches, nothing usable yet, each with a worker since 2026-12-25:
  - `goal2`: `winbcachefs`'s reader as `bcm`, and the quality checks (`quality.yml`). All its tests pass on Linux.
  - `writer`: export to a Mac's disk, below open directories; also two tests that failed on Macs.
  - `images`: tests with real disk images, `scripts/images/`.
  - `damage-checks`, on top of `goal2`: an entry leading to the wrong inode, a cut-off insert, a lost link target, a failed read.
- What a worker compiles runs on the cloud computer: push its branch as `cloud/NAME`, give the job, send the output back.
- `main` is pushed only in batches; branches `test/*` run on two Macs, `cloud/*` start nothing on GitHub and are for the
  cloud computer ([how](docs/agents/cloud-jobs.md)).

## Exact next step
1. Read the cloud computer's report on `cloud/goal2`: libraries updated, so audit and deny should pass now.
2. Test and check `writer`, `images` and `damage-checks`, merge them into `goal2`, run it on the cloud computer, then once as
   `test/goal2`.
3. Merge to `main` and push. The owner sets the secret `SONAR_TOKEN` and switches SonarCloud's Automatic Analysis off.
4. Damaged copies of the images against the new checks.
5. A review of goal 1.

## Open questions to the owner
1. The program's name: `bcm`, as proposed?
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
