#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Runs shellcheck, with its optional require-double-brackets, on every shell file of this repository, actionlint
# on the GitHub workflows, and rustfmt and clippy on crates/. The first two binaries (development tools, never
# shipped) are downloaded once, at pinned checksums. clippy compiles the engine in bcachefs-tools/, so it waits
# for the lock of heavy jobs.
# usage: scripts/lint.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/lint.sh" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
cd "$ROOT"

SHELLCHECK_VERSION=v0.10.0
SHELLCHECK_SHA256=6c881ab0698e4e6ea235245f22832860544f17ba386442fe7e9d629f8cbedf87
ACTIONLINT_VERSION=1.7.12
ACTIONLINT_SHA256=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
[[ "$(uname -s) $(uname -m)" = "Linux x86_64" ]] || die "the pinned tools are for Linux x86_64 only"
fetch_tool "https://github.com/koalaman/shellcheck/releases/download/$SHELLCHECK_VERSION/shellcheck-$SHELLCHECK_VERSION.linux.x86_64.tar.xz" \
  "$SHELLCHECK_SHA256" "shellcheck-$SHELLCHECK_VERSION"
fetch_tool "https://github.com/rhysd/actionlint/releases/download/v$ACTIONLINT_VERSION/actionlint_${ACTIONLINT_VERSION}_linux_amd64.tar.gz" \
  "$ACTIONLINT_SHA256" "actionlint-$ACTIONLINT_VERSION" 0
SHELLCHECK=$OUT/toolchain/shellcheck-$SHELLCHECK_VERSION/shellcheck

files=()
while IFS= read -r f; do
  [[ ! -f "$f" ]] || files+=("$f")
done < <(git ls-files --cached --others --exclude-standard -- '*.sh' '.githooks/*')
"$SHELLCHECK" -x --enable=require-double-brackets "${files[@]}"
echo "lint: ok: shellcheck $SHELLCHECK_VERSION on ${#files[@]} files"
"$OUT/toolchain/actionlint-$ACTIONLINT_VERSION/actionlint" -shellcheck "$SHELLCHECK"
echo "lint: ok: actionlint $ACTIONLINT_VERSION on .github/workflows"

mapfile -t rust < <(git ls-files --cached --others --exclude-standard -- 'crates/*.rs')
rustfmt --check "${rust[@]}"
echo "lint: ok: rustfmt on ${#rust[@]} files"

[[ -f "$ENGINE/Cargo.toml" ]] || die "clippy needs the engine in $ENGINE; run scripts/apply-patches.sh"
cd "$ROOT/crates"
CARGO_TARGET_DIR=$OUT/target-reader "$ROOT/scripts/heavy.sh" \
  cargo clippy --locked --workspace --all-targets -- -D warnings
echo "lint: ok: clippy on crates/"
