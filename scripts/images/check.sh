#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds bcm for this computer and checks it on the images of a bundle that bundle.sh made
# (docs/contracts/test-images.md). Needs no root. Works with macOS's own bash 3.2 and python3.
# usage: scripts/images/check.sh check|damage BUNDLE [--row ROW]... [--limit SECONDS]
#        check: every answer against the recorded ones; damage: copies of the images, cut short or with flipped bits
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
[[ $# -ge 2 && ("$1" = check || "$1" = damage) ]] ||
  { echo "usage: scripts/images/check.sh check|damage BUNDLE [--row ROW]... [--limit SECONDS]" >&2; exit 2; }
[[ "$(uname -s)" != Linux || -n "${BCW_HEAVY:-}" ]] ||
  exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/images/check.sh" "$@"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

command=$1 bundle=$2
shift 2
"$ROOT/scripts/images/fetch.sh"
build_reader
# /usr/bin first: on a Mac the python3 of Apple's tools, which every Mac that builds has.
PATH=/usr/bin:$PATH python3 -I "$ROOT/scripts/images/check.py" "$command" "$bundle" "$BCM" "$@"
