# Code-quality contract

The owner's direction, first given for `winbcachefs` and in force here: good code, no shortcuts. Keep the
upstream diff minimal and easy to maintain. When a slightly larger upstream change gives a clearly better
design, take it. Rewriting our own code beats keeping it messy.

1. **No shortcuts.** Not allowed: copying an upstream file and editing it instead of reusing it; the same
   logic in two places; a workaround without a recorded reason; a `TODO` or a silent stub instead of a gap;
   a skipped test that looks like a pass; an ignored error that means something; unexplained numbers.
2. **`unsafe` only for system calls and the engine's own interfaces**, one operation per block, each with
   its safety argument. Front ends forbid it.
3. **No panics on input.** Outside tests: no `unwrap`, `expect`, unchecked indexing or unchecked arithmetic
   on values that come from an image, a device or the user. Allocations sized by input have a cap.
4. **Errors say what to do next.** macOS errors become errnos in exactly one function.
5. **Tests come with the code.** A bug fix brings a test that failed before it.
6. **Comments are rare:** an invariant that is not obvious, a safety argument, a link to the upstream
   behaviour being followed. No history, no design discussion; that goes in `docs/`.
7. **Upstream-bound code** also follows upstream's own `AGENTS.md`, which wins there.
8. **Scripts** are bash with `set -euo pipefail`, `[[ ]]`, clean under shellcheck, and delete only below
   `/var/tmp/macbcachefs`.

A review asks: would upstream take this as it is; is there one place for each job; can a reader find the
reason for every workaround?
