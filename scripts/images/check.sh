#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds bcm for this computer and checks it on the images of a bundle that bundle.sh made
# (docs/test-images.md). Needs no root. Works with macOS's own bash 3.2 and python3.
# usage: scripts/images/check.sh BUNDLE [--export] [--row ROW]... [--limit SECONDS]
#        scripts/images/check.sh BUNDLE --hostile [--wide] [--row ROW]... [--seeds N] [--jobs N]
#        --hostile: on damaged copies of the images instead; all its options: scripts/images/hostile.py --help
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
[[ $# -ge 1 && "$1" != -* ]] ||
  { echo "usage: scripts/images/check.sh BUNDLE [--export] [--row ROW]... [--limit SECONDS] | BUNDLE --hostile ..." >&2; exit 2; }
[[ "$(uname -s)" != Linux || -n "${BCW_HEAVY:-}" ]] ||
  exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/images/check.sh" "$@"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

bundle=$1
shift
check=("$ROOT/scripts/images/check.py" check-bundle)
if [[ "${1:-}" = --hostile ]]; then
  check=("$ROOT/scripts/images/hostile.py")
  shift
fi
"$ROOT/scripts/images/fetch.sh"
build_reader debug
# /usr/bin first: on a Mac the python3 of Apple's tools, which every Mac that builds has.
PATH=/usr/bin:$PATH python3 -I "${check[@]}" "$bundle" "$BCM" "$@"
