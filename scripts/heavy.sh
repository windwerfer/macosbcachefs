#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Runs one heavy job (a build, a long test, a fuzz run) at the lowest priority, and only one at a time on this
# computer: the lock is shared with the sibling projects, and the owner works here too. A job started inside
# another runs at once. The pattern is winbcachefs's script of the same name; the lock's path must stay equal.
# No process of the job gets more than MACBCACHEFS_MEM_MB (6144) of memory of its own: one that grows past it fails,
# and the computer stays usable. Files mapped into memory do not count: read big images in blocks.
# usage: scripts/heavy.sh COMMAND [ARG...]
set -euo pipefail
LOCK=${BCW_HEAVY_LOCK:-/var/tmp/bcw/heavy.lock}
MEM_MB=${MACBCACHEFS_MEM_MB:-6144}

[[ $# -gt 0 ]] || { echo "usage: scripts/heavy.sh COMMAND [ARG...]" >&2; exit 2; }
renice -n 19 -p $$ > /dev/null
# Some containers have no disk priorities; that must not stop a build there.
ionice -c 3 -p $$ || echo "heavy.sh: no idle disk priority on this system, going on without it" >&2
[[ "$MEM_MB" =~ ^[1-9][0-9]*$ ]] || { echo "heavy.sh: MACBCACHEFS_MEM_MB is not a number: $MEM_MB" >&2; exit 2; }
ulimit -Sd $((MEM_MB * 1024)) || echo "heavy.sh: no memory limit on this system, going on without it" >&2
[[ -z "${BCW_HEAVY:-}" ]] || exec "$@"

mkdir -p "$(dirname "$LOCK")"
flock -n "$LOCK" true || echo "heavy.sh: another heavy job runs, waiting for it" >&2
export BCW_HEAVY=1
# -o: what the job leaves behind must not keep the lock
exec flock -o "$LOCK" "$@"
