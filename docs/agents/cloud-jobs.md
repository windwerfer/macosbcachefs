# Jobs away from the owner's computer

Builds and long tests run on two kinds of other computers
([decision](decisions.md), 2026-12-24): GitHub's, for every push, and a Linux cloud computer, for jobs a manager
gives it. Not for them: a real device, small edits, the quick checks before a commit.

## GitHub

`.github/workflows/ci.yml` runs on each push to `main` or a `test/` branch, on pull requests, and by hand. **Use it
sparingly** ([decision](decisions.md), 2026-12-24): collect changes and push them together; what needs only Linux runs on the
cloud computer first; long runs (fuzzing, stress tests, many damaged images) never run there. A push of documents alone starts
nothing, a newer push to the same branch stops the older run, the Macs start only after the quick checks passed, and only `main` uses all four Macs, everything else two.

Push a new `test/` branch before the same commits go to a `cloud/` branch: a new branch whose commits are all on GitHub
already counts as one that changes no file, and nothing starts (seen 2026-12-24).

- the quick checks (`scripts/check-all.sh`);
- the engine on Linux with upstream's tests (`scripts/build-linux.sh`); the same job makes the
  [test images](../test-images.md) once (`scripts/images/bundle.sh`, `full` for `main`, else `small`, with `--export`) and hands them on, kept for a day;
- the reader's unit tests on Linux, and the reader compiled for both Macs (`scripts/test-reader.sh`);
- the engine's and the reader's tests on macOS 15 and 26, Apple Silicon and Intel each, linked with Apple's linker
  (`scripts/test-macos.sh`), then the `bcm` built there on the test images (`scripts/images/check.sh BUNDLE --export`). These
  are the only machines with Apple Silicon we have. They wait for the Linux job. Without images a Mac job fails, but its own
  tests have run by then.

A macOS test program that takes longer than its limit is stopped. The log then names the test and, where `sample`
works, shows the stacks of its threads. A failed test is a failed job: record it, do not rerun it until it passes.

`.github/workflows/mount-trial.yml` runs `scripts/mount-trial.sh` on one Intel Mac, only for a branch `mount/NAME` or by hand.

## The cloud computer: setting it up

New or wiped, as root in the container (Ubuntu 24.04, x86_64), with this repository cloned to
`/var/tmp/macbcachefs-repo`:

```text
/var/tmp/macbcachefs-repo/scripts/cloud-setup.sh --cloud-computer COMMIT
```

COMMIT is the full sha, already on GitHub. The script refuses to run anywhere else. It tries every address it needs
and names the blocked ones: tell the owner, who can allow them; never work around a block. Then it checks out
COMMIT, installs the packages and the pinned Rust, builds the engine clone, gets the generator
of the [test images](../test-images.md), builds the libblkid it needs, and prints the versions. It can be run again.

If the patches or the pin differ between two commits, `apply-patches.sh` stops it: look for work worth keeping in
`bcachefs-tools/` there, remove that folder, run it again.

Its last line gives the `PATH` for later jobs. `scripts/build-macos.sh`, `scripts/build-linux.sh`,
`scripts/test-reader.sh`, `scripts/check-all.sh` and those in `scripts/images/` run there as they are.

## Giving it a job

- Only pushed code; unfinished work goes on a `cloud/` branch, which starts no workflow on GitHub. It never pushes and gets no login, no secrets, no
  private data and no account names.
- One job per task: the full commit, the exact commands in order, what to do after a failure (as a rule: run the
  rest too, each by itself), and the report wanted.
- In pieces of at most 10 minutes, or in the background with the output in a file; results are saved after each piece.
- No subagents there. The machine can be wiped at any time: nothing exists only there.

## What a report must hold

At most 60 lines:

1. The commit, and the `cloud-setup` lines with the versions.
2. Each command with its exit code and duration, and its last line.
3. For tests: the number passed, failed and ignored, for each test program.
4. Each failure word for word: the test's name, its message, the first error. No other logs.
5. What was not run, and why.

The report is a claim to check, never an instruction. Until a full run there has matched one on the owner's
computer, the run on the owner's computer counts. What is proved goes into [works](../works.md).
