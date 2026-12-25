# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- **Open fault on `main`, first priority:** one changed bit in the journal of a disk that was not shut down cleanly can make `bcm export`
  end with exit 0 and "0 files copied" (row `unclean`, flip-22-block602; since `patches/0023`). It must be exit 6. A worker is on it, branch
  `journal-loss` (/var/tmp/macbcachefs/journal/wt), from `hostile-images`. No release or advice to use `bcm` before it is fixed.
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes for damaged images (`patches/0015` to `0023`), which
  passed on two kinds of Mac. A push of it to GitHub runs all test images on four.
- `bcachefs-test-images` is public at 9b1699b with the rows of damaged images; `hostile-images` pins it.
- `hostile-images` (1bade7a): the damaged images, `check.sh --hostile` for random damage, the points of SonarCloud, the fixes for the causes
  that the bulk run found, and those of a separate review. Cloud job 20 compiles it, then runs the bulk again. Not run on a Mac.
- `nfs-trial` (d013fdb): `bcm mount` over NFS **works on macOS 15.8.3 Intel** (`mount-trial.yml` run 51811210557): seven trees, six right; ends
  cleanly; writes and another user refused. Fixed since, not run: link targets over 1023 bytes. Open: macOS leaves a damaged entry out of
  a listing without an error (G46 there); a stand-in file that fails when opened is proposed, decide after the next run. Cloud job 18
  compiles it.
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. The cloud's reports on jobs 18 (`nfs-trial`) and 20 (`hostile-images`). `nfs-trial` green: push it as `mount/nfs`, read what cp, ditto, tar
   and find say about the damaged entry, then decide G46 there.
2. `journal-loss`: check the worker's commits, compile in the cloud, a separate review, merge into `hostile-images`.
3. `hostile-images` once as `test/hostile-images` on two Macs, then `main`. `main`'s run shows whether the full bundle passes on Apple Silicon:
   for 23d1055 GitHub had no such computer free.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
