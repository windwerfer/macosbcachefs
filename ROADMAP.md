# Roadmap

Goals as checkable gates, in order. A goal is met when its gate ran and passed and
[docs/works.md](docs/works.md) names the command and the machine.

## 0. Foundation
- [x] Rules, roles, documents and their check: `scripts/docs-check.sh` passes.
- [x] `scripts/apply-patches.sh` builds `bcachefs-tools/` from `UPSTREAM` and `patches/`;
  `scripts/export-patches.sh` writes the series back.
- [x] A lint check (shellcheck now; rustfmt and clippy with the first crate), and one script that runs
  every check.

## 1. The engine builds for macOS
- [x] `os/macos_user` as a clean patch series. `cargo build` of `bcachefs-kernel` passes for
  `aarch64-apple-darwin` and `x86_64-apple-darwin`, and the Linux build still passes.
- [x] Every macOS error number reaches the engine as the right Linux errno, with tests
  ([G2](docs/gaps.md)).

## 2. Command-line reader on image files
- [x] Show the superblock, list, read one file, export a tree.
- [x] On a Mac: every image of the `bcachefs-test-images` profile we use (chosen at the start of this goal) gives the same result as on
  Linux, and the image is unchanged afterwards ([works](docs/works.md): four Macs, 38 rows, 2026-12-26).
- [x] Damaged and future-version images give an error: no panic, no hang ([works](docs/works.md): the rows on four Macs, 1536 randomly
  damaged copies on Linux; random damage has not run on a Mac).
- [x] The same on Apple Silicon, in GitHub's hosted CI, once the repository is public.
- [x] A separate code-quality and safety review of goals 1 and 2; its findings are settled.

## 3. How to mount: a comparison
- [ ] Two small experiments, measured and written down: a local read-only NFS server that macOS mounts
  itself, and an FSKit extension. The owner picks one ([G4](docs/gaps.md)).

## 4. Real disks
- [ ] The command-line reader reads a bcachefs partition on a USB disk on a Mac, and Linux confirms that
  the partition did not change.

## 5. Read-only mount in Finder
- [ ] A disk or image shows up in Finder, files copy out equal, every write is refused.

Not planned: writing, a kernel extension of our own, other filesystems.
