#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Runs the tests of check.py: with a stand-in for bcm that tells the truth, then one lie at a time. Compiles nothing,
# makes no image. Linux only; small enough to need no lock.
# usage: scripts/images/test-check.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/images/test-check.sh" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

[[ "$(uname -s)" = Linux ]] || die "the stand-in's trees need a disk that takes every name; run this on Linux"
"$ROOT/scripts/images/fetch.sh"
renice -n 19 -p $$ > /dev/null
python3 -I "$ROOT/scripts/images/test_check.py"
echo "test-check: ok"
