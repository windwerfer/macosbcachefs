#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Merges the sibling winbcachefs's image reader, as of COMMIT, into ours. crates/ORIGIN names the files, the
# commit last taken and our program's name. Each file is a three-way merge: theirs then, theirs now, ours;
# both of theirs with our names. Reads only the sibling's git objects, commits nothing. Changes nothing when
# the sibling has a file that ORIGIN does not name. Exits 1 when something is left to do by hand.
# usage: scripts/import-reader.sh [--any-branch] COMMIT   COMMIT must be on the sibling's main, or --any-branch
#        scripts/import-reader.sh --name NAME             gives our program and its crates another name
# WINBCACHEFS=DIR: the sibling's repository, if it is not beside our main checkout.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
ORIGIN=$ROOT/crates/ORIGIN
usage() { sed -n 's/^# usage: /usage: /p; s/^# \{8\}/       /p' "$0" >&2; exit 2; }

origin_field() { sed -n "s/^$1=//p" "$ORIGIN"; }

set_name() {
  [[ "$1" =~ ^[a-z][a-z0-9]+$ ]] || die "not a name for a program: $1"
  local dir files
  mapfile -t files < <(git -C "$ROOT" ls-files -- crates)
  (cd "$ROOT" && sed -i "s/$NAME/$1/g; s/${NAME^^}/${1^^}/g" "${files[@]}")
  for dir in "$ROOT/crates/$NAME"*; do
    git -C "$ROOT" mv "$dir" "$ROOT/crates/$1${dir#"$ROOT/crates/$NAME"}"
  done
  echo "import-reader: $NAME is $1 now in crates/. Left: rustfmt, the order in Cargo.lock, git grep -w $NAME"
}

# theirs COMMIT PATH: that file of the sibling with our names; its docs/ are not ours. Fails if there is none.
theirs() {
  sibling_git show "$1:$2" 2>/dev/null |
    sed "s/BCW/${NAME^^}/g; s/bcw/$NAME/g; s/winbcachefs/macosbcachefs/g; s#\bdocs/#../winbcachefs/docs/#g"
}
sibling_git() { git -C "$SIBLING" "$@"; }

NAME=$(origin_field name)
[[ -n "$NAME" ]] || die "$ORIGIN needs name="
changes=$(git -C "$ROOT" status --porcelain -- crates ':!crates/ORIGIN')
[[ -z "$changes" ]] || die "crates/ has uncommitted changes; commit or discard them first"

any_branch=
case "${1:-}" in
  --name) [[ $# -eq 2 ]] || usage; set_name "$2"; exit 0 ;;
  --any-branch) any_branch=1; shift ;;
  *) ;;
esac
[[ $# -eq 1 && "$1" != -* ]] || usage

common=$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)
SIBLING=${WINBCACHEFS:-${common%/.git}/../winbcachefs}
new=$(sibling_git rev-parse -q --verify "$1^{commit}") || die "no commit $1 in $SIBLING"
[[ -n "$any_branch" ]] || sibling_git merge-base --is-ancestor "$new" main ||
  die "$1 is not on the sibling's main; --any-branch takes it all the same"
old=$(origin_field commit)
sibling_git cat-file -e "$old^{commit}" || die "$SIBLING does not have $old, the commit last taken"

WORK=$(mktemp -d "$TMPDIR/import.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
todo=0
left() { echo "import-reader: $*" >&2; todo=1; }

while IFS= read -r there; do
  grep -qF "$there " "$ORIGIN" || left "new there: $there"
done < <(sibling_git ls-tree -r --name-only "$new" -- crates/bcw crates/bcw-core)
[[ "$todo" -eq 0 ]] || die "nothing was changed: name each new file in $ORIGIN, then run this again"

while read -r there here; do
  [[ "$here" != - ]] || continue
  theirs "$new" "$there" > "$WORK/new" || { left "gone there: $there, here $here"; continue; }
  if [[ ! -e "$ROOT/$here" ]]; then
    mkdir -p "$(dirname "$ROOT/$here")"
    cp "$WORK/new" "$ROOT/$here"
    echo "new: $here"
    continue
  fi
  theirs "$old" "$there" > "$WORK/old" || : > "$WORK/old"
  ! cmp -s "$WORK/old" "$WORK/new" || continue
  conflicts=0
  git merge-file -L ours -L "theirs, $old" -L "theirs, $new" --diff3 "$ROOT/$here" "$WORK/old" "$WORK/new" ||
    conflicts=$?
  case "$conflicts" in
    0) echo "merged: $here" ;;
    # git merge-file gives the number of conflicts, at most 127, or an error above that
    [1-9] | [1-9][0-9] | 1[01][0-9] | 12[0-7]) left "$conflicts conflict(s): $here" ;;
    *) die "git merge-file failed on $here" ;;
  esac
done < <(grep '^crates/' "$ORIGIN")

sed -i "s/^commit=.*/commit=$new/" "$ORIGIN"
[[ "$todo" -eq 0 ]] || die "crates/ is at $new but for what is named above"
echo "import-reader: ok: crates/ is at $new"
