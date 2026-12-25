# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- **Open fault on `main`, first priority:** one changed bit in the journal of a disk that was not shut down cleanly can make `bcm export`
  end with exit 0 and "0 files copied" (row `unclean`, flip-22-block602). No release or advice to use `bcm` before it is settled.
- `journal-loss` (580f603, on `hostile-images`): `bcm` ends with exit 6 whenever a damaged or torn flush was passed over. **Not to be merged
  before the owner has decided:** their rule of 2026-12-23 for all three systems says that a disk not removed safely gets a note and
  exit 0. Cloud job 21 tests the branch and looks up whether the engine went back one flush or several, and whether that state was empty.
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes for damaged images (`patches/0015` to `0023`), which
  passed on two kinds of Mac. A push of it to GitHub runs all test images on four.
- `bcachefs-test-images` is public at 9b1699b with the rows of damaged images; `hostile-images` pins it.
- `hostile-images` (074c73b): the damaged images, `check.sh --hostile` for random damage, the points of SonarCloud, the fixes for the causes
  that the bulk run found, and those of a separate review. At 1bade7a its 212 tests
  passed on Linux; clippy's two points are corrected since, not run again. Cloud job 20 runs the bulk at 1bade7a. Not run on a Mac.
- `nfs-trial` (d013fdb): `bcm mount` over NFS **works on macOS 15.8.3 Intel** (`mount-trial.yml` run 51811210557): seven trees, six right; ends
  cleanly; writes and another user refused. Fixed since, not run: link targets over 1023 bytes. Open: macOS leaves a damaged entry out of
  a listing without an error (G46 there); a stand-in file that fails when opened is proposed, decide after the next run. Its 225
  tests and the checks passed on Linux (cloud job 18); the second run on a Mac is `mount-trial.yml` run 51820993055, not read yet.
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. Cloud job 21 (`journal-loss`, all of `hostile-images` in it), then the owner's decision on the exit code, a separate review, the merge into
   `hostile-images`.
2. `nfs-trial`: the second run on a Mac passed (51820993055). A worker shows damaged entries as stand-ins that fail when opened (G46 there);
   then the cloud, then `mount/nfs` again.
3. `hostile-images` once as `test/hostile-images` on two Macs, then `main`. `main`'s run shows whether the full bundle passes on Apple Silicon:
   for 23d1055 GitHub had no such computer free.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. A disk whose newest journal flush is torn or damaged: note and exit 0, as decided on 2026-12-23, or exit 6?
2. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
3. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
