#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Compiles the engine library in bcachefs-tools/, and its tests, for both Mac architectures. Needs no Mac
# and no Apple SDK, so it links nothing and runs nothing: exit 0 means that it compiles, no more.
# Takes the clone as it is, uncommitted changes included.
# usage: scripts/build-macos.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/build-macos.sh" >&2; exit 2; }
[[ -n "${BCW_HEAVY:-}" ]] || exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/build-macos.sh"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

[[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"

export CARGO_TARGET_DIR=$OUT/target-macos
export MACOSX_DEPLOYMENT_TARGET=$MACOS_MIN

# The toolchain is the one rust-toolchain.toml names: the clone lies below it.
cd "$ENGINE"
for target in x86_64-apple-darwin aarch64-apple-darwin; do
  cargo build --locked -p bcachefs-kernel --target "$target"
  # The tests only compile: `true` stands in for the linker, so no test program is made.
  cargo test --locked --lib --no-run -p bcachefs-errno -p bcachefs-futex -p bcachefs-kernel --target "$target" \
    --config "target.$target.linker=\"true\""
done
echo "build-macos: ok: compiled $(engine_git describe --always --dirty) for x86_64 and aarch64"
echo "build-macos: NOT linked and NOT run: nothing here was tested on a Mac"
