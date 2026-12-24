# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- Goal 0 is finished. Goal 1: the macOS layer (`patches/`, 14) passes its tests on real Macs, Intel and Apple Silicon
  ([works](docs/works.md)). A review by somebody who wrote none of it is still missing.
- Goal 2 is being written on branches, nothing usable yet:
  - `reader`: `winbcachefs`'s reader as `bcm`, and the quality checks (`quality.yml`: SonarCloud, audit, deny, CodeQL). Its first
    run showed three failing tests: one fixed there, two (a name APFS accepts, holes in files) belong to `writer`.
  - `writer`, on top of `reader`: export to a Mac's disk, below open directories.
  - `images`, on top of `reader`: tests with real disk images, `scripts/images/`.
- `writer` and `images` end in a commit "WIP": their workers were cut off, nothing of it is built or reviewed. Brief a worker
  to look through each and finish it (the image tests also wait for `scripts/cloud-setup.sh`'s libblkid 2.40.1 or newer).
- `main` is pushed only in batches; branches `test/*` run on two Macs, `cloud/*` start nothing on GitHub and are for the
  cloud computer ([how](docs/agents/cloud-jobs.md)).

## Exact next step
1. Read the cloud computer's reports: the RCU stress test at 0bc2e65; the reader and the quality checks at 6af084a.
2. Finish and check `writer` and `images`, merge both into `reader`, run it on the cloud computer, then once as `test/reader`.
3. Merge to `main` and push. The owner sets the secret `SONAR_TOKEN` and switches SonarCloud's Automatic Analysis off.
4. The added damage checks (an entry leading to the wrong inode, a cut-off insert, a lost link target, a failed device read).
5. A review of goal 1.

## Open questions to the owner
1. The program's name: `bcm`, as proposed?
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
