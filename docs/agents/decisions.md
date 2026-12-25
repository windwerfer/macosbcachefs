# Decisions

The owner's decisions, dated, newest first. An entry is never edited; a new one supersedes it.

## 2026-12-25: names, test images, fixes, the mount trial
- The program is called `bcm`.
- The five new rows of damaged images go into the public `bcachefs-test-images`.
- The fixes for damaged images that the sibling ports already published go into this repository too, as bug fixes. Findings
  without a public fix stay out of it.
- The mount trial may use `sudo` on GitHub's throwaway Mac.

## 2026-12-24: builds, GitHub, what the repository holds
- Builds and long tests run at the lowest priority, one at a time, through `scripts/heavy.sh`; output goes to `/var/tmp`,
  not to `/tmp`. This replaces "or `/tmp`" of 2026-12-21.
- The project is public on GitHub. The manager pushes `main` after the checks passed; workers never push.
- The tests also run on GitHub's macOS computers, sparingly: they are lent to us for free.
- The repository holds what helps anybody who wants to use or develop it. How our own agents and computers are set up stays
  outside.

## 2026-12-22: start coding; test Mac over SSH
- Coding starts now. The details of the test Macs are sorted out later.
- Tests on a Mac run over **SSH**. Not set up yet.
- The test Macs run a recent macOS through OpenCore Legacy Patcher, so the plan's need for macOS 14.4 stands.

## 2026-12-22: a manager runs the project, workers do the work
The owner talks only to a manager session. The manager uses subagents for the work, to keep contexts small and
stop old text from steering new work. Written down in [manager.md](manager.md) and [worker.md](worker.md). This is the standing request to
use subagents.

## 2026-12-22: goal, hardware, sharing, publishing
- **Goal:** first a command-line reader, with a mount in Finder as the target.
- **Test Macs:** Intel Macs with recent macOS through OpenCore Legacy Patcher. So we build for
  Intel and Apple Silicon.
- **Sharing:** the Mac and Windows ports stay separate projects, so each can sit on its own bcachefs
  version. Shared is only what all projects need: the test images, later perhaps a neutral folder for more
  common parts.
- **GitHub:** public later, not in the first days.

## 2026-12-21: scope and boundaries
- **Read-only.** Writing is far in the future and out of scope.
- **Priorities:** data safety, reliability, code quality, and a sound project structure from day one.
- **Where agents write:** this folder and `bcachefs-test-images`. Other projects may be read; changing them
  needs a question first.
- **Build output** goes to `/var/tmp` or `/tmp`. The toolchain is shared with the other projects, because
  disk space is short.
- **Otherwise** the rules of the sibling projects apply. Commit trailers and "the owner pushes" come from
  there.
