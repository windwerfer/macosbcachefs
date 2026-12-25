#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Makes the reports SonarCloud imports, in the repository's root: for crates/ clippy-report.json, with paths from
# there, and lcov.info, the coverage of the unit tests on Linux; for check.py and hostile.py in scripts/images
# coverage.xml, that of their own tests. Needs cargo-llvm-cov, the component llvm-tools and Python's coverage (Ubuntu: python3-coverage).
# A finding does not fail it: lint.sh is the gate.
# usage: scripts/sonar-reports.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 0 ]] || { echo "usage: scripts/sonar-reports.sh" >&2; exit 2; }
[[ -n "${BCW_HEAVY:-}" ]] || exec "$ROOT/scripts/heavy.sh" "$ROOT/scripts/sonar-reports.sh"
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
[[ -f "$ENGINE/Cargo.toml" ]] || die "no engine in $ENGINE; run scripts/apply-patches.sh"
python3 -I -c 'import coverage' 2> /dev/null || die "Python's coverage is missing (Ubuntu: python3-coverage)"

export CARGO_TARGET_DIR=$OUT/target-sonar
cd "$ROOT/crates"
raw=$(mktemp "$TMPDIR/clippy.XXXXXX")
trap 'rm -f "$raw"' EXIT
cargo clippy --locked --workspace --all-targets --message-format=json > "$raw"
python3 -I - "$raw" "$ROOT/clippy-report.json" <<'EOF'
import json
import sys


def from_root(node):
    if isinstance(node, dict):
        name = node.get("file_name")
        if isinstance(name, str) and not name.startswith(("/", "<")):
            node["file_name"] = "crates/" + name
        for value in node.values():
            from_root(value)
    elif isinstance(node, list):
        for value in node:
            from_root(value)


with open(sys.argv[1]) as source, open(sys.argv[2], "w") as report:
    for line in source:
        message = json.loads(line)
        from_root(message)
        report.write(json.dumps(message) + "\n")
EOF
cargo llvm-cov --locked --workspace --lcov --output-path "$ROOT/lcov.info"

cd "$ROOT"
scripts/images/fetch.sh
export COVERAGE_FILE=$TMPDIR/check.coverage
python3 -I -m coverage run --include="$ROOT/scripts/images/check.py,$ROOT/scripts/images/hostile.py" scripts/images/test_check.py
python3 -I -m coverage xml -o coverage.xml
rm -f "$COVERAGE_FILE"
echo "sonar-reports: ok: clippy-report.json, coverage.xml and lcov.info ($(grep -c '^SF:' "$ROOT/lcov.info") source files)"
