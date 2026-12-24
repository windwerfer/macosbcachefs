#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Puts bcachefs-test-images, at the commit TEST_IMAGES names, into /var/tmp/macbcachefs/test-images: a clone of
# our own, so that work in a checkout beside this repository is neither used nor disturbed.
# usage: scripts/images/fetch.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/images/fetch.sh" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"

SHA=$(pin_field TEST_IMAGES sha)
URL=$(pin_field TEST_IMAGES url)
[[ "$SHA" =~ ^[0-9a-f]{40}$ ]] || die "TEST_IMAGES: sha=$SHA is not a full commit"
export GIT_TERMINAL_PROMPT=0 GIT_CEILING_DIRECTORIES=$OUT

[[ -d "$IMAGES_REPO/.git" ]] || git clone -q --no-checkout "$URL" "$IMAGES_REPO"
if [[ "$(git -C "$IMAGES_REPO" rev-parse HEAD)" != "$SHA" || ! -f "$IMAGES_REPO/bti" ]]; then
  git -C "$IMAGES_REPO" cat-file -e "$SHA^{commit}" 2> /dev/null || git -C "$IMAGES_REPO" fetch -q "$URL" "$SHA"
  git -C "$IMAGES_REPO" checkout -q --detach "$SHA"
fi
changes=$(git -C "$IMAGES_REPO" status --porcelain)
[[ -z "$changes" ]] || die "$IMAGES_REPO has changes; remove that folder and run this again: $changes"
