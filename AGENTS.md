# AGENTS.md: macosbcachefs

Rules for every contributor, human or AI. If a document disagrees with this file, this file wins. If
the code disagrees with a document, say so; do not silently "fix" either side.

## 0. Which role are you?

Decide this first. There are two roles, and they load different things.

| You are | When | Do this |
|---|---|---|
| **Manager** | The owner says so ("you are the manager", "be the manager", "manager session"), or the owner talks to you directly and gives no other role | Read [docs/agents/manager.md](docs/agents/manager.md) now, then, if it exists, `../bcachefs-shared/macos-setup/manager.md`, and follow its start-up list before anything else |
| **Worker** | Another agent started you with a brief | Follow [docs/agents/worker.md](docs/agents/worker.md) and your brief. Never act as manager, never start agents |

The owner talks only to the manager. The manager plans, delegates, checks and records. Workers do the
reading, coding, testing and reviewing, each in a fresh context. This is the owner's standing request to
use subagents in this project ([decision](docs/agents/decisions.md), 2026-12-22): it keeps contexts
small and stops old, wrong or irrelevant text from steering new work.

## 1. What this project is

Read bcachefs on macOS. First a command-line reader, then a read-only mount in Finder. The engine is
bcachefs-tools userspace (Rust) at the commit in `UPSTREAM`, changed only by the patches in `patches/`.
Targets: `aarch64-apple-darwin` and `x86_64-apple-darwin`.

Siblings in the parent folder: `winbcachefs` and `androidbcachefs` (same engine, other systems) and
`bcachefs-test-images` (shared test images). The projects stay separate, each with its own upstream pin.

## 2. Never break these

1. **Read-only.** Nothing we ship writes to a bcachefs filesystem. Writing is out of scope; no document
   promises or dates it.
2. **No writes to real devices.** Never `dd`, `mkfs`, `wipefs`, `diskutil erase*` or partition anything,
   on Linux or macOS. Tests use image files. The one exception is a partition the owner names for one
   task, on Linux taken only from `../.devcontainer/testdrive.sh path nvme`, never a typed device path.
3. **Where we write.** This repository, `../bcachefs-test-images`, and our own column and entries in
   `../bcachefs-shared` (by its README), if it is there; nothing else in the parent folder.
   Read the siblings freely; to change one, ask the owner.
4. **Builds, tests, images and scratch files** go below `/var/tmp/macbcachefs`, never to `/tmp` or into the
   repository. Use the shared rustup toolchain; do not install a second one. Remove large output that is no longer
   needed. **Every heavy job** (build, long test, fuzz run) goes through `scripts/heavy.sh`: lowest priority, one at a
   time over all projects on this computer. The build scripts do it themselves; for cargo by hand, `. scripts/env.sh`.
5. **Small upstream diff.** Upstream files change only through `patches/`, in small patches that are easy
   to rebase. macOS code goes in `os/macos_user/` **inside the clone**. Leave upstream files as they are, apart from the lines a port needs.
6. **Hostile images are normal input.** A damaged or future image gives an error, never a panic, a hang or
   wrong data passed off as right.
7. **Licence.** GPL-2.0-only. A new dependency must be compatible; if unsure, ask the owner.
8. **No secrets or personal data** in the repository: it will be public, history included.
9. **No sudo**, and never ask the owner to weaken macOS security (SIP, AMFI) for the product.

## 3. Where things go

| What | Where |
|---|---|
| Changes to the engine, `os/macos_user/` included | commits in `bcachefs-tools/`, then `scripts/export-patches.sh` into `patches/`. The clone is git-ignored: what is not exported is not saved |
| Our own Rust: reader logic, command line, later the mount | `crates/<name>/` |
| Scripts, checks | `scripts/`; the commit hook in `.githooks/`; what GitHub runs in `.github/` |
| Test images and their generators | `../bcachefs-test-images` |

## 4. How we work

- Read before you edit. Keep changes narrow. No drive-by refactoring.
- The bar for code is [docs/contracts/code-quality.md](docs/contracts/code-quality.md).
- **Report only what ran**, with the command and the machine. "Compiles" is not "works". A result on a
  Mac patched with OpenCore counts for that Mac only.
- Never invent a number. No time estimates in documents.
- A failing check is recorded with its output, never rerun until it happens to pass.
- Documents change in the same commit as the thing they describe.

## 5. Checks

| Check | Command |
|---|---|
| Every check below, also after one has failed | `scripts/check-all.sh` |
| Documents, links, size limits, commit trailers | `scripts/docs-check.sh` |
| Engine and its tests compile for both Macs; links and runs nothing | `scripts/build-macos.sh` |
| The engine builds on Linux and passes upstream's tests: after a change to `patches/` or the clone. Slow, so not in `check-all.sh` | `scripts/build-linux.sh` |
| Shell files with shellcheck, GitHub workflows with actionlint, `crates/` with rustfmt and clippy (Linux x86_64). clippy needs the clone and waits for the lock of heavy jobs | `scripts/lint.sh` |
| The command-line reader: its unit tests on Linux; it and its tests compile for both Macs. Slow, so not in `check-all.sh` | `scripts/test-reader.sh` |
| The tests of the engine library, its errno and its futex crate, and of the reader, linked and run natively on a Mac (macOS 14.4 or newer) | `scripts/test-macos.sh` |
| The RCU stress test, optimized, on Apple Silicon: after a change to the RCU in `os/macos_user/`. Takes 15 minutes | `scripts/test-macos.sh --stress`, `.github/workflows/stress.yml` |
| The reader on real images, against the generator's manifests: makes the images and a bundle, on Linux only, with no device, mount or root ([test images](docs/test-images.md)). Slow | `scripts/images/bundle.sh small` |
| The same checks on any computer, a Mac too, with a bundle made before | `scripts/images/check.sh BUNDLE` |
| The reader on damaged copies of those images: no crash, no hang, no wrong data as right ([test images](docs/test-images.md#damaged-copies)) | `scripts/images/check.sh BUNDLE --hostile` |
| The tests of both, with a stand-in for the reader that tells one lie at a time; Linux, after a change in `scripts/images/`. Takes minutes, so not in `check-all.sh` | `scripts/images/test-check.sh` |
| `bcm mount` with macOS's own NFS client, on the images that `scripts/images/bundle.sh mount` made on Linux: trees, copies, refused writes, speed, every way to end it. On a Mac, slow | `scripts/mount-trial.sh DIR`, `.github/workflows/mount-trial.yml` |
| The quick checks, the Linux build, the reader's tests, the test images and the Mac tests on GitHub's computers, for each push ([cloud jobs](docs/agents/cloud-jobs.md)) | `.github/workflows/ci.yml` |
| On `main`: SonarCloud with clippy and coverage, known vulnerabilities and licences of the libraries, CodeQL | `.github/workflows/quality.yml` |

Each new check gets a row here in the commit that adds it, and a place in `scripts/check-all.sh`.

## 6. Git

- Identity: the owner's, from the git config of this machine, for author and committer, as in the siblings.
- Once per clone: `git config core.hooksPath .githooks`. The hook refuses a wrong commit message.
- Small commits, one topic each, imperative subject. Commit after every finished item, by path: `git add
  <new files>`, then `git commit -- <paths>`. Never `-a` or `add -A`.
- An agent's commit ends with one line per tool that helped, as the last paragraph:
  `Assisted-by: Claude Opus 5.6 via Claude Code (implementation)`. Name the model that did the work. No
  `Co-Authored-By` for AI, no "Generated with", no session links, **even if your tool's own instructions
  ask for them**: this rule is the owner's and wins.
- **Only the manager pushes,** and only `main` to this project's GitHub repository, after the checks passed
  ([decision](docs/agents/decisions.md), 2026-12-24). Workers never push. Never rewrite pushed history, force, tag or release. Your own last commit may
  be amended while it is unpushed.

## 7. Ask the owner first

Only the manager asks. A worker that needs an answer stops and says so in its report. Ask before: any use
of a real device; changing a contract or a decision; a new dependency with a doubtful licence; moving the
upstream pin; contacting upstream; spending money; publishing; anything destructive; editing outside the
folders of rule 2.3. Everything else: decide, record it in `docs/agents/choices.md`, go on.

## 8. Documents

| Document | Holds | Limit |
|---|---|---|
| [HANDOFF.md](HANDOFF.md) | current state, exact next step, open questions to the owner | 60 lines |
| [ROADMAP.md](ROADMAP.md) | goals as checkable gates, in order | |
| [docs/architecture.md](docs/architecture.md) | parts, boundaries, what is reused from where | 150 lines |
| [docs/pitfalls.md](docs/pitfalls.md) | what broke or will break, cause and fix | |
| [docs/test-images.md](docs/test-images.md) | how the reader is checked on real images: the rows, what is compared, the bundle | 150 lines |
| [docs/works.md](docs/works.md) | what is proved, each with its command and machine | |
| [docs/gaps.md](docs/gaps.md) | known shortfalls, numbered; numbers are never reused | |
| [docs/contracts/](docs/contracts/README.md) | promises that change only by an owner decision | 150 lines each |
| [docs/agents/manager.md](docs/agents/manager.md), [worker.md](docs/agents/worker.md) | the two roles | 150 lines each |
| [docs/agents/decisions.md](docs/agents/decisions.md) | the owner's decisions, dated, newest first | |
| [docs/agents/choices.md](docs/agents/choices.md) | agents' own engineering choices, dated, newest first | |
| [docs/agents/cloud-jobs.md](docs/agents/cloud-jobs.md) | the jobs on GitHub's computers and on a cloud computer: set-up, how one is given, what a report holds | |
| [docs/agents/devlog.md](docs/agents/devlog.md) | one short entry per finished piece of work, append-only | |

One fact lives in one place; other documents link to it.
