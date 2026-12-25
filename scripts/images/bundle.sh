#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# On Linux: makes real bcachefs images with the engine's own `bcachefs` and the generator pinned in TEST_IMAGES,
# packs them, checks bcm on them and records its answers: a bundle that check.sh takes on any computer
# (docs/test-images.md). Image files only: no device, no mount, no root.
# usage: scripts/images/bundle.sh small|full [--export]
#        small: the rows for every push; full: also the old versions, lz4, gzip and the large folders
#        --export: check export too
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
usage() { echo "usage: scripts/images/bundle.sh small|full [--export]" >&2; exit 2; }
[[ $# -eq 1 || ($# -eq 2 && "$2" = --export) ]] || usage
case "$1" in
  small) profile=windi-bundle ;;
  full) profile=windi-full ;;
  *) usage ;;
esac
[[ -n "${BCW_HEAVY:-}" ]] || exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/images/bundle.sh" "$@"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

[[ "$(uname -s)" = Linux ]] || die "images are made on Linux only"
[[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"
"$ROOT/scripts/images/fetch.sh"
blkid=$("$ROOT/scripts/images/libblkid.sh")

# The programs. From here on, so that rustup takes the toolchain of rust-toolchain.toml.
cd "$ROOT"
(cd "$ENGINE" && CARGO_TARGET_DIR=$OUT/target-linux cargo build --locked --bin bcachefs)
bcachefs=$OUT/target-linux/debug/bcachefs
build_reader
fixture=$("$IMAGES_REPO/fixture/build.sh" --tools "$ENGINE" --target-dir "$OUT/target-linux/bc-fixture")
engines=(--fixture-bin "$fixture")
if [[ "$1" = full ]]; then
  # Upstream's own writer of lz4 and gzip fails; the generator's repository has the fix.
  writer=$("$IMAGES_REPO/writer/build-writer.sh" --url "$(upstream_field url)" --sha "$(upstream_field sha)" \
    --src "$OUT/image-writer/src" --target-dir "$OUT/image-writer/target" \
    --toolchain "$(sed -n 's/^channel = "\([^"]*\)".*/\1/p' rust-toolchain.toml)")
  engines+=(--writer-bin "$writer")
fi
[[ -z "$blkid" ]] || export LD_LIBRARY_PATH=$blkid${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}

BUNDLE=$OUT/images-$1/bundle
rm -rf "${BUNDLE%/*}"
mkdir "${BUNDLE%/*}"
python3 -I "$ROOT/scripts/images/check.py" bundle "$BUNDLE" "$BCM" "$bcachefs" \
  --profile "$profile" --profile trust --add-row symlinks --add-row damaged-dirent "${engines[@]}" "${@:2}"
echo "bundle: ok: $(du -sh "$BUNDLE" | cut -f 1) in $BUNDLE"
