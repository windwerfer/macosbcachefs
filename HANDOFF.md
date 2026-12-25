# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes (`patches/0015` to `0023`) and, since 2026-12-26, all of `hostile-images`: damaged
  disks, `check.sh --hostile`, and what the journal of a disk not shut down cleanly lost: at most one flush back is a note with the time
  of the last mount and exit 0 (the owner's rule of 2026-12-23), more is exit 6. Proof in [works](docs/works.md); small points open: G54, G55.
- `bcachefs-test-images` is public at 9b1699b; `TEST_IMAGES` pins it.
- `nfs-trial` (a075ed8, worktree `/var/tmp/macbcachefs/mount/wt`): `bcm mount` over NFS works on macOS 15.8.3 Intel; a review's 11 points are settled. The
  fourth run (`mount-trial.yml` 51852987537 at d43cba8) failed in one check only, which was wrong itself and is corrected, not run again (works.md there).
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. Read `main`'s run on GitHub after the merge (the full bundle on four Macs; for 23d1055 GitHub had no Apple Silicon free), and the end of cloud
   job 23: the wide run with a release build.
2. G54 and G55 (small), in a fresh worker.
3. `nfs-trial`: merge the new `main` into it, the cloud, `mount/nfs` once more (the corrected check), then `main`.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
