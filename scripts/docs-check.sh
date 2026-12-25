#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Checks the documents and commit messages against AGENTS.md sections 6 and 8: required files, size
# limits, relative links, and that no commit has a forbidden or malformed AI trailer. It cannot tell
# whether an agent's commit lacks its trailer.
# usage: scripts/docs-check.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/docs-check.sh" >&2; exit 2; }
cd "$ROOT"

REQUIRED=(
  AGENTS.md CLAUDE.md README.md ROADMAP.md HANDOFF.md LICENSE UPSTREAM
  docs/architecture.md docs/pitfalls.md docs/works.md docs/gaps.md
  docs/agents/manager.md docs/agents/worker.md
  docs/agents/decisions.md docs/agents/choices.md docs/agents/devlog.md docs/agents/cloud-jobs.md
  docs/contracts/README.md docs/contracts/read-only.md docs/contracts/code-quality.md
  scripts/lib.sh scripts/apply-patches.sh scripts/export-patches.sh scripts/lint.sh scripts/check-all.sh
)
HANDOFF_MAX=60
DOC_MAX=150

fail=0
problem() { echo "docs-check: $*" >&2; fail=1; }

for f in "${REQUIRED[@]}"; do
  [[ -f "$f" ]] || problem "missing $f"
done
[[ "$(git config core.hooksPath)" = .githooks ]] || [[ -n "${CI:-}" ]] ||
  problem "commit hook is off: run git config core.hooksPath .githooks"
[[ "$(cat CLAUDE.md 2>/dev/null)" = "@AGENTS.md" ]] || problem "CLAUDE.md must be the one line @AGENTS.md"

limit() {
  local n
  [[ -f "$1" ]] || return 0
  n=$(wc -l < "$1")
  [[ "$n" -le "$2" ]] || problem "$1 has $n lines, at most $2"
}
limit HANDOFF.md "$HANDOFF_MAX"
for f in docs/architecture.md docs/test-images.md docs/agents/manager.md docs/agents/worker.md docs/contracts/*.md; do
  limit "$f" "$DOC_MAX"
done

mapfile -t docs < <(git ls-files --cached --others --exclude-standard -- '*.md')
for f in "${docs[@]}"; do
  [[ -f "$f" ]] || continue
  while IFS= read -r link; do
    case "$link" in
      '' | \#* | *://* | mailto:*) continue ;;
    esac
    [[ -e "$(dirname "$f")/${link%%#*}" ]] || problem "$f: broken link: $link"
  done < <(grep -oE '\]\([^) ]+\)' "$f" | sed -E 's/^\]\((.*)\)$/\1/' || true)
done

commits=0
if git rev-parse -q --verify HEAD >/dev/null; then
  for c in $(git rev-list HEAD); do
    commits=$((commits + 1))
    .githooks/commit-msg <(git log -1 --format=%B "$c") || problem "commit $(git log -1 --format='%h %s' "$c")"
  done
fi

[[ "$fail" -eq 0 ]] || exit 1
echo "docs-check: ok: ${#REQUIRED[@]} required files, ${#docs[@]} documents, $commits commits"
