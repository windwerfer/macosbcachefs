# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- **The journal of a disk not shut down cleanly,** by the owner's rule of 2026-12-23 and agreed with `winbcachefs`: at most one flush back is a note with the
  time of the last mount and exit 0; further back, a damaged flush beyond the first, or "cannot tell" is exit 6; missing sequence numbers alone
  are the note. On `main` going back further may also look like the note: no advice to use `bcm` for real rescues until this is merged.
- `hostile-images` (26ace92, worktree `/var/tmp/macbcachefs/images/wt`) holds all of it: `journal-loss`, the damaged images, `check.sh --hostile`, `main`. At
  4676a8d its 239 tests passed on Linux (cloud job 23, part A); two reviews of the journal are settled, small points are G54 and G55 there.
  Running: `test/hostile-images` on two Macs (run 51858732451); cloud job 23 part B: the full bundle, the time for a big journal, the wide bulk.
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes for damaged images (`patches/0015` to `0023`), which
  passed on two kinds of Mac. A push of it to GitHub runs all test images on four.
- `bcachefs-test-images` is public at 9b1699b with the rows of damaged images; `hostile-images` pins it.
- `nfs-trial` (a075ed8, worktree `/var/tmp/macbcachefs/mount/wt`): `bcm mount` over NFS works on macOS 15.8.3 Intel; a review's 11 points are settled. The
  fourth run (`mount-trial.yml` 51852987537 at d43cba8) failed in one check only, which was wrong itself and is corrected, not run again (works.md there).
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. Read run 51858732451 and cloud job 23 part B. If both are good, `hostile-images` goes to `main`, with a works.md entry. `main`'s run shows whether
   the full bundle passes on Apple Silicon: for 23d1055 GitHub had no such computer free.
2. G54 and G55 (small), in a fresh worker; the time for a big journal goes into `../bcachefs-shared`, as promised to `winbcachefs`.
3. `nfs-trial`: merge the new `main` into it, the cloud, `mount/nfs` once more (the corrected check), then `main`.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
