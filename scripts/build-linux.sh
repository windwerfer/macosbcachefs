#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds the engine in bcachefs-tools/ for this Linux machine, then runs upstream's own test suite on it:
# the reference our patches must not change. Takes the clone as it is, uncommitted changes included.
# usage: scripts/build-linux.sh   (TEST_LIMIT: the seconds one test program may take, 900 by default)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/build-linux.sh" >&2; exit 2; }
[[ -n "${BCW_HEAVY:-}" ]] || exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/build-linux.sh"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

[[ "$(uname -s)" = Linux ]] || die "this is the Linux reference build; it needs Linux"
[[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"

export CARGO_TARGET_DIR=$OUT/target-linux
# The toolchain is the one rust-toolchain.toml names: the clone lies below it.
cd "$ENGINE"
limit_tests
cargo build --locked -p bcachefs-kernel
cargo test --locked --no-fail-fast
echo "build-linux: ok: built and tested $(engine_git describe --always --dirty)"
