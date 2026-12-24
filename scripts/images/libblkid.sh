#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# `bcachefs format` refuses a libblkid older than 2.40.1, and Ubuntu 24.04 has 2.39.3. Where the system's is too old,
# this builds a newer one, once, below /var/tmp/macbcachefs, and prints the folder to put into LD_LIBRARY_PATH;
# elsewhere it does and prints nothing. The build needs the packages of scripts/images/apt-packages.txt.
# The way is androidbcachefs's (scripts/cloud-setup.sh there).
# usage: scripts/images/libblkid.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/images/libblkid.sh" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

VERSION=2.40.4
SHA256=6b94d1ca33b786cd12e90461a3cac1867e7ad10b469e5bc67f4e8f89e3e03a9d

# new_enough [DIR]: whether the libblkid that programs get, with DIR in LD_LIBRARY_PATH, is 2.40.1 or newer.
new_enough() {
  LD_LIBRARY_PATH=${1:-${LD_LIBRARY_PATH:-}} python3 -Ic 'import ctypes, re, sys
version = ctypes.c_char_p()
ctypes.CDLL("libblkid.so.1").blkid_get_library_version(ctypes.byref(version), None)
sys.exit([int(n) for n in re.findall(r"\d+", version.value.decode())[:3]] < [2, 40, 1])'
}

! new_enough || exit 0
prefix=$OUT/toolchain/libblkid-$VERSION
if [[ ! -e "$prefix/ok" ]]; then
  source=$OUT/toolchain/util-linux-$VERSION
  rm -rf "$source" "$prefix"
  fetch_tool "https://github.com/util-linux/util-linux/archive/refs/tags/v$VERSION.tar.gz" "$SHA256" "util-linux-$VERSION"
  # The version is otherwise asked of git, which this is not.
  echo "$VERSION" > "$source/.tarball-version"
  mkdir -p "$OUT/logs"
  log=$OUT/logs/libblkid.log
  (cd "$source" && ./autogen.sh &&
    ./configure --disable-all-programs --enable-libblkid --disable-static --prefix="$prefix" &&
    make -j"$(nproc)" && make install-exec) > "$log" 2>&1 || die "libblkid $VERSION does not build: $log"
  new_enough "$prefix/lib" || die "the new libblkid in $prefix is not the one programs get"
  touch "$prefix/ok"
  rm -rf "$source"
fi
printf '%s\n' "$prefix/lib"
