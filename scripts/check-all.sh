#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Runs every quick check of AGENTS.md section 5, also after one has failed; exits 1 if any failed. The slow
# ones are run by hand or by .github/workflows/ci.yml: build-linux.sh, build-macos.sh, test-macos.sh, test-reader.sh,
# mount-trial.sh, and those of scripts/images/.
# usage: scripts/check-all.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/check-all.sh" >&2; exit 2; }

CHECKS=(docs-check lint)

failed=()
for check in "${CHECKS[@]}"; do
  "$ROOT/scripts/$check.sh" || failed+=("$check")
done
[[ ${#failed[@]} -eq 0 ]] || { echo "check-all: FAILED: ${failed[*]}" >&2; exit 1; }
echo "check-all: ok: ${CHECKS[*]}"
