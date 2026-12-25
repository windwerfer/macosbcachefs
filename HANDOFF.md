# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes for damaged images (`patches/0015` to `0023`), which
  passed on two kinds of Mac. A push of it to GitHub runs all test images on four.
- `bcachefs-test-images` is public at 9b1699b with the rows of damaged images; `hostile-images` pins it.
- `hostile-images`: the damaged images, `check.sh --hostile` for random damage, the points of SonarCloud. The bulk run failed on 24 of
  1536 copies (its `docs/works.md`); the engine's fixes cured 5, a worker settles the other causes. Cloud job 17 checks b825f81.
- `nfs-trial`: `bcm mount` over NFS **works on macOS 15.8.3 Intel** (`mount-trial.yml` run 51811210557): seven trees, six right; ends
  cleanly; writes and another user refused. A worker settles link targets over 1023 bytes, which macOS cuts without an error, the test of
  the socket, and looks at the speed of small files.
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
1. Look at `ci.yml` and `quality.yml` for `main`.
2. `hostile-images`: take the worker's commits, run `test-reader.sh`, `lint.sh`, `bundle.sh full --export` and the bulk run in the cloud,
   a separate review, then once as `test/hostile-images`, then `main`.
3. `nfs-trial`: the same, the trial again as `mount/nfs`, once also on Apple Silicon.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
