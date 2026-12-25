# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- **The journal of a disk not shut down cleanly,** by the owner's rule of 2026-12-23 and agreed with `winbcachefs`: at most one flush back is a note with the
  time of the last mount and exit 0; further back, a damaged flush beyond the first, or "cannot tell" is exit 6; missing sequence numbers alone
  are the note. On `main` going back further may also look like the note: no advice to use `bcm` for real rescues until this is merged.
- `journal-loss` (d255ea8, on `hostile-images`, worktree `/var/tmp/macbcachefs/journal/wt`) builds that; 227 tests passed on Linux (cloud job 22). A
  separate review said **not ready for `main`**: with more than 32 journal buckets a blank one hides whole newer flushes, read errors are
  silent, and healthy disks may be called damaged. A worker corrects it. Cloud job 22 part B runs the bulk at d255ea8.
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes for damaged images (`patches/0015` to `0023`), which
  passed on two kinds of Mac. A push of it to GitHub runs all test images on four.
- `bcachefs-test-images` is public at 9b1699b with the rows of damaged images; `hostile-images` pins it.
- `hostile-images` (074c73b): the damaged images, `check.sh --hostile` for random damage, the points of SonarCloud, the fixes for the causes
  that the bulk run found, and those of a separate review. At 1bade7a its 212 tests
  passed on Linux; clippy's two points are corrected since, not run again. Cloud job 20 runs the bulk at 1bade7a. Not run on a Mac.
- `nfs-trial` (a075ed8, worktree `/var/tmp/macbcachefs/mount/wt`): `bcm mount` over NFS works on macOS 15.8.3 Intel; a review's 11 points are settled. The
  fourth run (`mount-trial.yml` 51852987537 at d43cba8) failed in one check only, which was wrong itself and is corrected, not run again (works.md there).
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. `journal-loss`: the worker's report, the cloud (tests, the hostile rows, the time to read a large journal), a look at the corrections by a
   fresh reviewer, the merge into `hostile-images`.
2. `hostile-images` once as `test/hostile-images` on two Macs, then `main`. `main`'s run shows whether the full bundle passes on Apple Silicon:
   for 23d1055 GitHub had no such computer free.
3. `nfs-trial`: merge the new `main` into it, the cloud, `mount/nfs` once more (the corrected check), then `main`.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
