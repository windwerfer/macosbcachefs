# shellcheck shell=bash
# shellcheck disable=SC2034 # the variables set here are for the scripts that source this file
# SPDX-License-Identifier: GPL-2.0-only
# Helpers the scripts share; sourced after ROOT is set.

# The one root of build output and downloads (AGENTS.md rule 2.4).
OUT=/var/tmp/macbcachefs
export TMPDIR=$OUT/tmp
mkdir -p "$TMPDIR"
# The engine clone and its one working branch.
ENGINE=$ROOT/bcachefs-tools
ENGINE_BRANCH=macos
# Our own clone of bcachefs-test-images, always at the pin in TEST_IMAGES (scripts/images/fetch.sh).
IMAGES_REPO=$OUT/test-images
# The oldest macOS that has the futex calls we use (docs/pitfalls.md).
MACOS_MIN=14.4

# Without this, git run in a damaged clone would find this repository instead and work on that.
export GIT_CEILING_DIRECTORIES=$ROOT

die() { echo "$(basename "$0" .sh): $*" >&2; exit 1; }

# pin_field FILE sha|url: that field of the pin in FILE (UPSTREAM, TEST_IMAGES); fails when it is missing.
pin_field() {
  local value
  value=$(sed -n "s/^$2=//p" "$ROOT/$1")
  [[ -n "$value" ]] || die "$1 needs $2="
  printf '%s\n' "$value"
}

# upstream_field sha|url: that field of the engine's pin.
upstream_field() { pin_field UPSTREAM "$1"; }

# engine_git ARG...: git in the clone, without the user's own settings, which could change what a
# patch looks like (diff.*, format.*) or how it is applied (am.*).
engine_git() {
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C "$ENGINE" "$@"
}

# need_settled_engine: fails unless the clone is on its branch, with nothing half done or uncommitted.
need_settled_engine() {
  local gitdir changes
  gitdir=$(engine_git rev-parse --absolute-git-dir 2>/dev/null) || die "$ENGINE is not a git clone"
  [[ ! -e "$gitdir/rebase-apply" && ! -e "$gitdir/rebase-merge" ]] ||
    die "a git am or rebase is unfinished in $ENGINE; finish or abort it first"
  [[ "$(engine_git symbolic-ref -q --short HEAD)" = "$ENGINE_BRANCH" ]] ||
    die "$ENGINE is not on branch $ENGINE_BRANCH; bring your work there first"
  changes=$(engine_git status --porcelain --untracked-files=normal)
  [[ -z "$changes" ]] || die "$ENGINE has uncommitted changes; commit or discard them first"
}

# format_series SHA DIR: the clone's commits above SHA as patches in DIR. The output depends on the
# commits' content only, so it can be compared with patches/. Fails if a commit gives no patch.
format_series() {
  local commits patches
  engine_git format-patch -q --no-signature --zero-commit --full-index -N -o "$2" "$1..HEAD"
  commits=$(engine_git rev-list --count "$1..HEAD")
  patches=$(find "$2" -name '*.patch' | wc -l)
  [[ "$commits" -eq "$patches" ]] ||
    die "$commits commit(s) give $patches patch(es): a merge commit cannot be exported"
}

# fetch_tool URL SHA256 NAME [STRIP]: download the tarball URL, check it against SHA256 and unpack it into
# $OUT/toolchain/NAME, without its STRIP (1) top directories. Does nothing when that exists.
fetch_tool() {
  local file=$OUT/dl/${1##*/} dir=$OUT/toolchain/$3
  [[ ! -d "$dir" ]] || return 0
  mkdir -p "$OUT/dl" "$OUT/toolchain"
  if ! sha256sum -c --status <<< "$2  $file" 2>/dev/null; then
    curl --proto '=https' -sSfL -o "$file" "$1"
    sha256sum -c --quiet <<< "$2  $file" || die "wrong checksum: $file from $1"
  fi
  rm -rf "$dir.tmp"
  mkdir "$dir.tmp"
  # The archive's owners would count for root, and may not exist in a container.
  tar xf "$file" --no-same-owner -C "$dir.tmp" --strip-components="${4:-1}"
  mv "$dir.tmp" "$dir"
}

# name_commit: sets BCM_COMMIT, which cargo builds into `bcm version`: this repository's commit, with -dirty after a
# change. Every script that builds bcm calls it, as another value would build bcm again. Sources without git have none.
name_commit() {
  [[ -e "$ROOT/.git" ]] || return 0
  BCM_COMMIT=$(git -C "$ROOT" describe --always --dirty --abbrev=12 --exclude='*') ||
    die "git does not name the commit of $ROOT"
  export BCM_COMMIT
}

# build_reader debug|release: builds bcm for this computer where test-reader.sh and test-macos.sh build it too, and sets
# BCM to it.
build_reader() {
  local target profile_dir profile=$1 optimized=''
  [[ "$profile" != release ]] || optimized=--release
  [[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"
  name_commit
  export MACOSX_DEPLOYMENT_TARGET=$MACOS_MIN
  if [[ "$(uname -s)" = Darwin ]]; then
    target=$(cd "$ROOT" && rustc -vV | sed -n 's/^host: //p')
    export CARGO_TARGET_DIR=$OUT/target-macos
    profile_dir=$CARGO_TARGET_DIR/$target/$profile
    (cd "$ROOT/crates" && cargo build --locked ${optimized:+"$optimized"} -p bcm --target "$target")
  else
    export CARGO_TARGET_DIR=$OUT/target-reader
    profile_dir=$CARGO_TARGET_DIR/$profile
    (cd "$ROOT/crates" && cargo build --locked ${optimized:+"$optimized"} -p bcm)
  fi
  BCM=$profile_dir/bcm
  [[ -x "$BCM" ]] || die "cargo built no $BCM"
  [[ "$("$BCM" version)" = *"${BCM_COMMIT:-unknown}"* ]] || die "$BCM is not of commit ${BCM_COMMIT:-unknown}"
}

# On Linux: each test program that cargo runs is stopped, and fails, after TEST_LIMIT seconds (900). After 60 s
# Rust names a test that still runs. One that hangs would otherwise hold the lock of heavy.sh.
limit_tests() {
  local arch
  arch=$(uname -m | tr '[:lower:]' '[:upper:]')
  [[ "${TEST_LIMIT:=900}" =~ ^[1-9][0-9]*$ ]] || die "TEST_LIMIT is not a number of seconds: $TEST_LIMIT"
  export "CARGO_TARGET_${arch}_UNKNOWN_LINUX_GNU_RUNNER=timeout --verbose --kill-after=10 $TEST_LIMIT"
}
