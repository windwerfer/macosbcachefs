# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes (`patches/0015` to `0023`) and, since 2026-12-26, all of `hostile-images`: damaged
  disks, `check.sh --hostile`, and what the journal of a disk not shut down cleanly lost: at most one flush back is a note with the time
  of the last mount and exit 0 (the owner's rule of 2026-12-23), more is exit 6. The full bundle passes on four Macs, 1536 randomly
  damaged copies on Linux ([works](docs/works.md)). Small points open: G54, G55. Nothing runs in the cloud or on GitHub.
- `bcachefs-test-images` is public at 9b1699b; `TEST_IMAGES` pins it.
- `journal-loss` (fe54f29, worktree `/var/tmp/macbcachefs/journal/wt`): G54 fixed, G55 made cheaper for most disks. In review; cloud job 25 compiles and runs it.
- `nfs-trial` (86c274a, worktree `/var/tmp/macbcachefs/mount/wt`): `bcm mount` over NFS works on macOS 15.8.3 Intel; a review's 11 points are settled. The
  fourth run failed in one check only, which was wrong itself and is corrected, not run again (works.md there). `main` is merged into it, and it says
  at the start that a disk was not removed safely; cloud job 24 compiles and tests that.
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. `journal-loss`: the review, cloud job 25, then `main`.
2. Later, once `winbcachefs` has merged its `torn-write`: its check of each bit of a damaged journal header (G28), with its origin named.
3. `nfs-trial`: cloud job 24, then `mount/nfs` once more on a Mac (the corrected check), then `main`.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
