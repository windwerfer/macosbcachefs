#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Writes the commits of bcachefs-tools/ above the pin into patches/, replacing the old series.
# usage: scripts/export-patches.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/export-patches.sh" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

SHA=$(upstream_field sha)
need_settled_engine
engine_git merge-base --is-ancestor "$SHA" HEAD 2>/dev/null || die "$ENGINE is not based on the pin $SHA"

# The new series is complete before the old one goes, so a failure leaves patches/ as it was.
SERIES=$(mktemp -d "$TMPDIR/series.XXXXXX")
trap 'rm -rf "$SERIES"' EXIT
format_series "$SHA" "$SERIES"
shopt -s nullglob
new=("$SERIES"/*.patch)
old=("$ROOT"/patches/*.patch)
if [[ ${#new[@]} -eq 0 ]]; then
  # More likely a clone where the series was never applied than a wish to drop all of it.
  [[ ${#old[@]} -eq 0 ]] ||
    die "the clone has no commits but patches/ has ${#old[@]}; run scripts/apply-patches.sh, or git rm them if they are to go"
  echo "export-patches: no commits above $SHA, no patches"
  exit 0
fi
mkdir -p "$ROOT/patches"
[[ ${#old[@]} -eq 0 ]] || rm -f "${old[@]}"
mv "${new[@]}" "$ROOT/patches/"
echo "export-patches: ${#new[@]} patch(es) in patches/"
