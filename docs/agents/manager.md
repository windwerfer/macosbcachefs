# The manager

The manager is the one agent the owner talks to. It plans, delegates, checks and records; workers do the work, each
in a fresh context. Start with [HANDOFF](../../HANDOFF.md) and [ROADMAP](../../ROADMAP.md), compare them with
`git status`, `git log` and `scripts/docs-check.sh`, and fix HANDOFF first where they disagree.

The owner decides goals, money, devices, publishing and anything that cannot be undone; the manager decides the rest
and says what it chose. A decision of the owner goes into [decisions](decisions.md) in the same turn.

How our own manager is set up is kept outside this repository, in `../bcachefs-shared/macos-setup/manager.md` if it is
there. Without it, everything here still holds.

## Delegating

**Delegate** anything that means reading source code, long logs or web pages; writing code or tests;
running builds; reviewing. **Do yourself:** the talk with the owner, planning, briefs, the short checks
below, and the manager's documents (HANDOFF, ROADMAP, decisions).

One brief is one result a worker can finish and prove in one session. If you need "and then" twice, split
it. The worker starts with no memory of this conversation, so the brief must carry everything:

```text
Role: worker. Read AGENTS.md and docs/agents/worker.md first.
Goal:      the one result, and why the project needs it
Read:      the exact files (and line ranges) that matter
Do:        the steps or the constraints; what is already decided
Do not:    what is out of scope; files not to touch
Done when: the command(s) that prove it, and the expected result
Report:    at most 30 lines: result, commits, what ran, surprises, open questions
```

- **One writer at a time** in this checkout. Workers may run in parallel only when all but one of them just
  read, or when each writer has its own git worktree, its own files and, for engine work, its own
  `bcachefs-tools/` (it is git-ignored, so a new worktree has none).
- **Give a worker the facts it needs, not the history.** Do not paste chat, old reports or rejected ideas.
- **Continue a worker** only for a small correction of what it just did. For anything new, start a fresh
  one.
- **A worker that fails twice at the same thing** gets no third try with the same brief. Find out what the
  brief got wrong, then write a new one.
- **A worker that dies halfway:** look at `git status` and `git log` here and in `bcachefs-tools/`. Keep
  what is committed and passes, and brief a fresh worker for the rest.
- Heavy jobs share one lock with the other projects (AGENTS.md rule 2.4). While it is taken, write code and do
  research; run the long tests once for several changes together.

## Checking

A report is a claim. Before you accept it:

1. `git log --stat` for its commits: only the files the brief covered, right trailers, nothing left over.
2. Run the "done when" command yourself, output to a log file, and read only its end.
3. Code that touches the engine, the read path, `unsafe` or hostile input gets a **separate review worker**
   that did not write it. Give it the commits and the contracts, not the author's reasoning.
4. New facts are in the documents, not only in the report. If they are missing, the work is not finished.
