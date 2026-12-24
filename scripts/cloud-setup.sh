#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Makes a new Linux x86_64 cloud container (Ubuntu 24.04, as root) ready for this project's jobs
# (docs/agents/cloud-jobs.md). Only for that throwaway machine: it installs packages and Rust, so it refuses to
# start without --cloud-computer, on another system, or as another user than root. Safe to run again: what is
# there is kept.
# usage: scripts/cloud-setup.sh --cloud-computer COMMIT
#        (the full sha; REPO, the checkout to make or to use, is /var/tmp/macbcachefs-repo by default)
set -euo pipefail
[[ $# -eq 2 && "$1" = --cloud-computer && "$2" =~ ^[0-9a-f]{40}$ ]] ||
  { echo "usage: scripts/cloud-setup.sh --cloud-computer COMMIT (40 hex digits)" >&2; exit 2; }
COMMIT=$2
REPO=${REPO:-/var/tmp/macbcachefs-repo}
URL=https://github.com/windwerfer/macosbcachefs
HERE=$(cd "$(dirname "$0")/.." && pwd)
RUSTUP_VERSION=1.29.4
RUSTUP_SHA256=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
say() { echo "cloud-setup: $*"; }
fail() { say "FAIL: $*" >&2; exit 1; }

wrong=()
os=$(. /etc/os-release && echo "${ID-} ${VERSION_ID-}")
[[ "$os" = "ubuntu 24.04" ]] || wrong+=("the system is $os, not ubuntu 24.04")
[[ "$(uname -m)" = x86_64 ]] || wrong+=("the processor is $(uname -m), not x86_64")
[[ "$EUID" -eq 0 ]] || wrong+=("the user is not root")
[[ ${#wrong[@]} -eq 0 ]] || fail "not the cloud computer, nothing done:$(printf ' %s;' "${wrong[@]}")"
trap 'say "FAIL: line $LINENO: $BASH_COMMAND" >&2' ERR
for t in curl git; do command -v "$t" > /dev/null || fail "no $t: this script expects it in the image"; done

# 1. Every address that the set-up, the checks and the builds download from.
ADDRESSES=(
  http://archive.ubuntu.com/ubuntu/dists/noble/Release
  http://security.ubuntu.com/ubuntu/dists/noble-security/Release
  # A release's file is on another host, which the answer leads to
  https://github.com/koalaman/shellcheck/releases/download/v0.10.0/shellcheck-v0.10.0.linux.x86_64.tar.xz
  # A tag's archive is on a third one; the version is in scripts/images/libblkid.sh
  https://codeload.github.com/util-linux/util-linux/tar.gz/refs/tags/v2.40.4
  https://static.rust-lang.org/rustup/release-stable.toml
  https://index.crates.io/config.json
  https://static.crates.io/crates/cfg-if/cfg-if-1.0.0.crate
)
blocked=()
for u in "${ADDRESSES[@]}"; do
  answer=$(curl -sSIL -m 20 --retry 2 -o /dev/null -w '%{http_code} %{url_effective}' "$u" 2> /dev/null) || true
  # 429: the host answers, but asks for fewer requests.
  [[ "$answer" =~ ^(200|429)\  ]] || { h=${answer#*//}; blocked+=("${h%%/*} (${answer%% *})"); }
done
# Asked by git: a container's proxy can refuse a repository's web page and still serve git.
mapfile -t pins < <(sed -n 's/^url=//p' "$HERE/UPSTREAM" "$HERE/TEST_IMAGES")
for u in "${pins[@]}"; do
  GIT_TERMINAL_PROMPT=0 timeout 60 git ls-remote -q "$u" HEAD > /dev/null 2>&1 || blocked+=("git: $u")
done
[[ ${#blocked[@]} -eq 0 ]] || fail "addresses blocked or not answering: ${blocked[*]}"
say "all $((${#ADDRESSES[@]} + ${#pins[@]})) addresses answer"

# 2. The repository at COMMIT. docs-check.sh wants the hook on; apply-patches.sh wants an identity.
export GIT_TERMINAL_PROMPT=0
[[ -d "$REPO/.git" ]] || git clone -q "$URL.git" "$REPO"
cd "$REPO"
if [[ "$(git rev-parse HEAD)" != "$COMMIT" ]]; then
  changes=$(git status --porcelain)
  [[ -z "$changes" ]] || fail "$REPO has uncommitted changes: $changes"
  git cat-file -e "$COMMIT^{commit}" 2> /dev/null || git fetch -q origin "$COMMIT"
  git checkout -q --detach "$COMMIT"
fi
git config core.hooksPath .githooks
[[ -n "$(git config user.name || true)" ]] || git config user.name placeholder
[[ -n "$(git config user.email || true)" ]] || git config user.email placeholder@example.invalid

# 3. Packages: what the engine links and bindgen need, what libblkid is built with, and what this and the other
# scripts unpack and parse with.
mapfile -t packages < <(cat scripts/apt-packages.txt scripts/images/apt-packages.txt)
missing=()
for p in "${packages[@]}" python3 xz-utils; do
  [[ "$(dpkg-query -W -f='${db:Status-Status}' "$p" 2> /dev/null || true)" = installed ]] || missing+=("$p")
done
if [[ ${#missing[@]} -gt 0 ]]; then
  say "installing ${missing[*]}"
  apt-get -qq update
  DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends "${missing[@]}" > /dev/null
fi

# 4. The Rust that rust-toolchain.toml names, with both Mac targets. rustup checks what it downloads.
export PATH=${CARGO_HOME:-$HOME/.cargo}/bin:$PATH
if ! command -v rustup > /dev/null; then
  init=$(mktemp -d)/rustup-init
  curl --proto '=https' -sSfL -o "$init" \
    "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/x86_64-unknown-linux-gnu/rustup-init"
  sha256sum -c --quiet <<< "$RUSTUP_SHA256  $init" || fail "wrong checksum: rustup-init $RUSTUP_VERSION"
  chmod +x "$init"
  RUSTUP_INIT_SKIP_PATH_CHECK=yes "$init" -q -y --profile minimal --default-toolchain none > /dev/null
  rm -r "${init%/*}"
fi
read -r rust components targets < <(python3 -Ic 'import tomllib
t = tomllib.load(open("rust-toolchain.toml", "rb"))["toolchain"]
print(t["channel"], ",".join(t["components"]), ",".join(t["targets"]))')
rustup -q toolchain install "$rust" --no-self-update --profile minimal -c "$components" -t "$targets"

# 5. The patched engine and the sources of its dependencies and the reader's.
scripts/apply-patches.sh
for workspace in bcachefs-tools crates; do
  # From inside: the .cargo/ there counts
  cd "$REPO/$workspace"
  cargo fetch --locked --quiet
done

# 6. The test images: their generator, and a libblkid that `bcachefs format` accepts.
cd "$REPO"
scripts/images/fetch.sh
blkid=$(scripts/images/libblkid.sh)

# 7. The summary, from the folder the builds run in.
[[ "$(rustc -V)" = "rustc $rust "* ]] || fail "the builds would use $(rustc -V), not $rust: is RUSTUP_TOOLCHAIN set?"
"$REPO/scripts/heavy.sh" true
say "$(rustup -V 2> /dev/null), $(rustc -V), $(cargo -V)"
say "$(cc --version | head -n 1), $(git --version), liburcu $(pkg-config --modversion liburcu), blkid $(pkg-config --modversion blkid)"
say "for the test images: libblkid ${blkid:-of the system}"
say "$(nproc) processors, $(free -h | awk '/^Mem:/ { print $2 }') memory, $(df -h --output=avail /var/tmp | tail -n 1 | tr -d ' ') free in /var/tmp"
say "ready: $(git -C "$REPO" rev-parse HEAD) in $REPO; for cargo and the build scripts: export PATH=$(dirname "$(command -v cargo)"):\$PATH"
