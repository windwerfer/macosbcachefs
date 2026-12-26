# HANDOFF

Current state only, at most 60 lines. History is in the [devlog](docs/agents/devlog.md).

## State
- `main`: goal 1 is met; the reader `bcm` of goal 2 with the siblings' fixes (`patches/0015` to `0023`) and, since 2026-12-26, all of `hostile-images`: damaged
  disks, `check.sh --hostile`, and what the journal of a disk not shut down cleanly lost: at most one flush back is a note with the time
  of the last mount and exit 0 (the owner's rule of 2026-12-23), more is exit 6. The full bundle passes on four Macs, 1536 randomly
  damaged copies on Linux ([works](docs/works.md)). Small points open: G54, G55. Nothing runs in the cloud or on GitHub.
- `bcachefs-test-images` is public at 9b1699b; `TEST_IMAGES` pins it.
- `bcm mount`, a read-only mount over NFS, is on `main` since 2026-12-26: it works on macOS 15.8.3 Intel, five runs ([works](docs/works.md)). Goal 3 is still open: the
  comparison with FSKit, Apple Silicon, Finder by hand.
- `fskit-trial` (36d96d3, not pushed): research for FSKit, `docs/mount-fskit.md` there. A module of our own needs a paid Apple account;
  our reader behind macFUSE's module would show roughly what FSKit costs.
- `rcu-both` is a counter-test, not for `main`.

## Exact next step
0. Branch `second-look` (its newest commit, worktree `/var/tmp/macbcachefs/journal/wt`), after `winbcachefs`'s review of its reader (`/var/tmp/join/review2.md`): a truncate that was
   cut off is no damage, a wrong count is judged when all files are read, a subvolume without a folder is named. Cloud job 28 at 80187a1: all green but one test, corrected since and not run again. Then apply
   the drafts `e7.py` (a symlink whose size was cut), then `e3.py` (last words with an old disk, G24), both in `/var/tmp/macbcachefs/tmp/second-look`, not tried;
   a review, the cloud's wide run, `main`.
   In the same branch, so that all systems say the same (rules R1 and R8 of `../bcachefs-shared/reader-behaviour.md`; agreed with `winbcachefs`):
   - a file whose recorded sector count does not fit its extents is damaged, exit 6, by default not copied, `--rescue` gives it; not if `i_sectors_dirty` is set
     (the owner, 2026-12-26, in `winbcachefs`'s decisions.md; closes G22);
   - data past a file's end that no logged operation explains is damage, exit 6; reserved or unwritten space there is sound;
   - a missing disk is exit 6 in every command, with the words that files may be missing or older; no file is called damaged for it (changes G24).
   None of these rules is built. What a worker found by reading: `/var/tmp/macbcachefs/tmp/second-look/notes-rules.md`.
1. After the next push of code: look whether macOS 15 on Apple Silicon got a computer; at 7cd27b4 it did not, the other three passed.
2. Later, once `winbcachefs` has merged its `torn-write`: its check of each bit of a damaged journal header (G28), with its origin named.
3. `bcm mount` on macOS 26 with Apple Silicon (G34): push `mount/nfs` again when there is a reason; GitHub had none free on 2026-12-26, twice.
4. FSKit: step 1 of `docs/mount-fskit.md`, if the owner allows macFUSE there. Then the comparison for the owner.

## Open questions to the owner
1. May the FSKit experiment install macFUSE on GitHub's throwaway Mac? Recommended: yes, for the experiment only.
2. Needed only for tests on the owner's own Macs: the exact macOS version, and access over SSH.
