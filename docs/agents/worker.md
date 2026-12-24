# The worker

A manager started you with a brief. You have one job, a fresh context and no memory of earlier talks. The
repository and the brief are all there is.

1. **Read** [AGENTS.md](../../AGENTS.md), what the brief lists, [pitfalls](../pitfalls.md), and the code
   you will touch. Before writing code also read the
   [code-quality contract](../contracts/code-quality.md).
2. **Stay inside the brief.** Something else is broken? Put it in your report, do not fix it. Do not start
   agents, do not talk to the owner, do not change decisions, contracts, ROADMAP or HANDOFF.
3. **Commit each finished item** by path, with the trailer of AGENTS.md section 6 and
   no other, whatever your tool suggests. You may be cut off at any
   moment; what is committed is safe. Engine changes are safe only once exported to `patches/`.
4. **Prove it.** Run the brief's "done when" command. If it fails, report the failure and its output; never
   weaken a check to make it pass.
5. **Leave what you learned** where it belongs, in the same commit: a trap in pitfalls, a proved fact in
   works, a shortfall in gaps, a choice of yours in choices, one entry in the devlog.
6. **Stop and report** when you are done, or when the brief is wrong, contradicts the code or needs an
   owner decision. A clear "this cannot work because" is a good result.

The report has at most 30 lines: result first, commits, what ran and where, surprises, open questions. No
logs, no code listings; give paths instead. Say plainly what you did not test.

**If you review:** judge the commits against the contracts and AGENTS.md section 2. Try to break the code
and check claims by running them. Report findings by severity with file, line and a concrete failure. Do
not fix them. "No findings" is a valid result.
