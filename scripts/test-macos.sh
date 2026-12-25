#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# On a Mac: builds the tests of the engine library, its errno and its futex crate, and those of the command-line reader
# in crates/, for this Mac's processor, links them with Apple's linker and runs them, the reader's also when the
# engine's failed. One test at a time, so that the last name printed is the test that hung or
# crashed. Takes clone and crates/ as they are, uncommitted changes included. Works with macOS's own bash 3.2.
# usage: scripts/test-macos.sh [--stress]
#        --stress: instead of all that only the RCU stress test, optimized: 800 seconds
#        (TEST_LIMIT: the seconds one test program may take, 900 by default)
#        scripts/test-macos.sh --watch PROGRAM [ARG...]   for cargo: runs one test program within TEST_LIMIT
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
usage() { echo "usage: scripts/test-macos.sh [--stress]" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
export TEST_LIMIT=${TEST_LIMIT:-900}
[[ "$TEST_LIMIT" =~ ^[1-9][0-9]*$ ]] || die "TEST_LIMIT is not a number of seconds: $TEST_LIMIT"

# say_hung PID: what is known about a program that ran out of time. All of it goes to stdout, where the name of
# the running test still waits for its line end.
say_hung() {
  local stacks
  printf '\ntest-macos: HANG: stopped after %s s: the last test named above, or the exit if a result follows it\n' "$TEST_LIMIT"
  stacks=$(mktemp "$TMPDIR/sample.XXXXXX")
  if sample "$1" 2 -file "$stacks" > /dev/null 2>&1; then
    echo "test-macos: the stacks of its threads:"
    cat "$stacks"
  else
    echo "test-macos: sample(1) gave no stacks"
  fi
  rm -f "$stacks"
}

# watch PROGRAM [ARG...]: runs it and exits with its status, or with 124 when it ran out of time.
watch() {
  local end status=0
  "$@" &
  child=$!
  # Also when this script is interrupted: a program in the background does not see Ctrl-C.
  trap 'kill -KILL "$child" 2> /dev/null || true' EXIT
  end=$((SECONDS + TEST_LIMIT))
  while kill -0 "$child" 2> /dev/null; do
    if [[ "$SECONDS" -ge "$end" ]]; then
      say_hung "$child"
      exit 124
    fi
    sleep 1
  done
  wait "$child" || status=$?
  trap - EXIT
  [[ "$status" -le 128 ]] ||
    printf '\ntest-macos: CRASH: signal %s; the last test named above was running\n' "$((status - 128))"
  exit "$status"
}

if [[ "${1:-}" = --watch ]]; then
  shift
  [[ $# -gt 0 ]] || usage
  watch "$@"
fi
[[ $# -eq 0 || ($# -eq 1 && "$1" = --stress) ]] || usage

# version_number X.Y[.Z]: X.Y as one number that can be compared.
version_number() {
  local major minor rest
  IFS=. read -r major minor rest <<< "$1.0"
  echo $((major * 1000 + minor))
}

[[ "$(uname -s)" = Darwin ]] || die "this runs the tests natively; it needs a Mac"
macos=$(sw_vers -productVersion)
[[ "$(version_number "$macos")" -ge "$(version_number "$MACOS_MIN")" ]] ||
  die "this is macOS $macos; the engine needs $MACOS_MIN or newer"
sdk=$(xcrun --show-sdk-version) || die "Apple's linker is missing; run xcode-select --install"
command -v cargo > /dev/null || die "no cargo; install Rust with rustup (https://rustup.rs)"
[[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"

export CARGO_TARGET_DIR=$OUT/target-macos
export MACOSX_DEPLOYMENT_TARGET=$MACOS_MIN
name_commit

# run_tests DIR ARG...: the tests that ARG... selects in the workspace DIR, each program watched.
harness=(--test-threads=1)
run_tests() {
  local dir=$1
  shift
  (cd "$dir" && cargo test --locked --no-fail-fast "$@" --target "$target" \
    --config "target.$target.runner=['$ROOT/scripts/test-macos.sh', '--watch']" -- "${harness[@]}")
}

# The toolchain is the one rust-toolchain.toml names: both workspaces lie below it.
cd "$ROOT"
target=$(rustc -vV | sed -n 's/^host: //p')
echo "test-macos: macOS $macos on $(uname -m), SDK $sdk, $(rustc -V) for $target"
if [[ "${1:-}" = --stress ]]; then
  harness+=(--ignored urcu_tests::stress)
  log=$(mktemp "$TMPDIR/stress.XXXXXX")
  run_tests "$ENGINE" --release --lib -p bcachefs-kernel 2>&1 | tee "$log" || die "FAILED: the stress test"
  # A name that selects no test would pass too.
  grep -q '^test result: ok\. 1 passed;' "$log" || die "the stress test did not run"
  rm -f "$log"
  echo "test-macos: ok: the RCU stress test of $(engine_git describe --always --dirty) on macOS $macos, $target"
  exit 0
fi
# Every test of the macOS layer has to be in what runs here: the RCU's were in Linux's test build alone for a while.
harness=(--list)
listed=$(run_tests "$ENGINE" --lib -p bcachefs-errno -p bcachefs-futex -p bcachefs-kernel) ||
  die "FAILED: the engine's tests do not build"
harness=(--test-threads=1)
missing=
while read -r name; do
  grep -q "\(^\|::\)$name: test\$" <<< "$listed" || missing="$missing $name"
done < <(awk '/cfg\(target_os = "linux"\)/ {linux = 1} /^ *#\[test\]/ {test = 1}
  /^ *(fn|mod) / {if (test && !linux) {sub(/^ *fn /, ""); sub(/\(.*/, ""); print}; test = linux = 0}' \
  "$ENGINE"/os/macos_user/*.rs)
[[ -z "$missing" ]] || die "FAILED: tests in os/macos_user that a Mac does not build:$missing"
failed=
run_tests "$ENGINE" --lib -p bcachefs-errno -p bcachefs-futex -p bcachefs-kernel || failed="the engine's tests"
run_tests "$ROOT/crates" --workspace --lib --test '*' || failed="${failed:+$failed and }the reader's tests"
[[ -z "$failed" ]] || die "FAILED: $failed"
echo "test-macos: ok: linked and tested $(engine_git describe --always --dirty) and crates/ on macOS $macos, $target"
