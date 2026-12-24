#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds bcachefs-tools/ = pinned upstream (UPSTREAM) + patches/*.patch, on branch macos. Clones when it
# is missing. Refuses a clone with changes or commits that are not in patches/.
# usage: scripts/apply-patches.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/apply-patches.sh" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

SHA=$(upstream_field sha)
URL=$(upstream_field url)
SERIES=$(mktemp -d "$TMPDIR/series.XXXXXX")
trap 'rm -rf "$SERIES"' EXIT
shopt -s nullglob
PATCHES=("$ROOT"/patches/*.patch)

# matches_patches: whether the clone's commits are exactly patches/.
matches_patches() {
  format_series "$SHA" "$SERIES"
  diff -rq "$SERIES" "$ROOT/patches" >/dev/null 2>&1
}

[[ -e "$ENGINE" ]] || git init -q -b "$ENGINE_BRANCH" "$ENGINE"
need_settled_engine
if ! engine_git rev-parse -q --verify HEAD >/dev/null; then
  # The user's git settings count here: a proxy may be needed.
  git -C "$ENGINE" fetch -q --depth 1 "$URL" "$SHA"
  engine_git checkout -q -b "$ENGINE_BRANCH" "$SHA"
fi

if [[ "$(engine_git rev-parse HEAD)" != "$SHA" ]]; then
  engine_git merge-base --is-ancestor "$SHA" HEAD 2>/dev/null ||
    die "$ENGINE is not based on the pin $SHA; save its work, then remove it to rebuild it"
  matches_patches ||
    die "$ENGINE has other commits than patches/; run scripts/export-patches.sh to keep them, or remove the clone to rebuild it"
  echo "apply-patches: already applied: ${#PATCHES[@]} patch(es) on $SHA"
  exit 0
fi

[[ ${#PATCHES[@]} -gt 0 ]] || { echo "apply-patches: no patches: plain upstream at $SHA"; exit 0; }

GIT_COMMITTER_NAME=$(git -C "$ROOT" config user.name) || die "git config user.name is not set"
GIT_COMMITTER_EMAIL=$(git -C "$ROOT" config user.email) || die "git config user.email is not set"
export GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL
# The options keep what git am would drop or alter: a [tag] in a subject, CR line ends, empty commits.
if ! engine_git -c advice.mergeConflict=false am --quiet --keep-non-patch --keep-cr --quoted-cr=nowarn \
  --whitespace=nowarn --empty=keep "${PATCHES[@]}"; then
  engine_git am --abort
  die "patches/ does not apply to $SHA; the clone is plain upstream"
fi
matches_patches ||
  die "applied, but patches/ is not in the form export-patches.sh writes; run it and review git diff patches/"
echo "apply-patches: ${#PATCHES[@]} patch(es) applied on $SHA"
