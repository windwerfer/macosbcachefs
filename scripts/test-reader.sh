#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Runs the unit tests of the command-line reader in crates/ on Linux, then compiles it and its tests for both
# Mac architectures. No Mac program is linked or run. Takes bcachefs-tools/ and crates/ as they are.
# usage: scripts/test-reader.sh   (TEST_LIMIT: the seconds one test program may take, 900 by default)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/test-reader.sh" >&2; exit 2; }
[[ -n "${BCW_HEAVY:-}" ]] || exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/test-reader.sh"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

[[ "$(uname -s)" = Linux ]] || die "the tests run on Linux here; on a Mac use cargo test in crates/"
[[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"

export CARGO_TARGET_DIR=$OUT/target-reader
export MACOSX_DEPLOYMENT_TARGET=$MACOS_MIN
name_commit

cd "$ROOT/crates"
limit_tests
cargo test --locked --workspace
for target in x86_64-apple-darwin aarch64-apple-darwin; do
  # The programs are compiled whole but not made: `true` stands in for the linker.
  cargo test --locked --workspace --no-run --target "$target" --config "target.$target.linker=\"true\""
done
echo "test-reader: ok: tested on Linux, compiled for x86_64 and aarch64 Macs"
echo "test-reader: NOT linked for a Mac and NOT run on one"
