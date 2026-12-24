# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- Goal 0 is finished. Nothing is usable yet, and nothing has run on a Mac.
- Goal 1: `patches/` holds 14 patches. 0005 to 0013 are the macOS layer, `os/macos_user`; 0014 maps macOS's error numbers
  to Linux's. 0003 and 0004 were reworded and 0004 extended on 2026-12-24.
- A fresh `scripts/apply-patches.sh` gives the same tree, and an export changes nothing.
- **Not accepted yet:** `scripts/build-macos.sh` and `scripts/build-linux.sh` have not run on the current series. What
  ran before: [works](docs/works.md).

## Exact next step
1. Run both build scripts on the current series.
2. The workflow for GitHub (branch `ci`): the first run of the macOS layer on real Macs, Intel and Apple Silicon.
3. Goal 2: the command-line reader starts as a copy of `winbcachefs`'s `bcw` (branch `reader`); then the writer for macOS,
   the damage checks and the image tests.
4. A link check as a script ([G9](docs/gaps.md)), and the RCU stress test, which is ignored by default and has not run.
5. A review of goal 1 by somebody who wrote none of it.

## Open questions to the owner
Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
