#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Runs one heavy job (a build, a long test, a fuzz run) at the lowest priority, and only one at a time on this
# computer: the lock is shared with the sibling projects, and the owner works here too. A job started inside
# another runs at once. The pattern is winbcachefs's script of the same name; the lock's path must stay equal.
# On Linux a process of the job that uses more than MACBCACHEFS_MEM_MB (6144) of memory of its own, swap included, is
# killed, so that the computer stays usable. Only what is used counts, not what is reserved (the engine reserves
# gigabytes), and not mapped files: read big images in blocks.
# usage: scripts/heavy.sh COMMAND [ARG...]
set -euo pipefail
LOCK=${BCW_HEAVY_LOCK:-/var/tmp/bcw/heavy.lock}
MEM_MB=${MACBCACHEFS_MEM_MB:-6144}

[[ $# -gt 0 ]] || { echo "usage: scripts/heavy.sh COMMAND [ARG...]" >&2; exit 2; }
renice -n 19 -p $$ > /dev/null
# Some containers have no disk priorities; that must not stop a build there.
ionice -c 3 -p $$ || echo "heavy.sh: no idle disk priority on this system, going on without it" >&2
[[ "$MEM_MB" =~ ^[1-9][0-9]*$ ]] || { echo "heavy.sh: MACBCACHEFS_MEM_MB is not a number: $MEM_MB" >&2; exit 2; }
[[ -z "${BCW_HEAVY:-}" ]] || exec "$@"

# Kills what grows too big below process $1, until that one ends.
watch_memory() {
  local pid mb name
  while sleep 2 && [[ -d /proc/$1 ]]; do
    while read -r pid; do
      mb=$(awk '/^(RssAnon|VmSwap):/ { kb += $2 } END { print int(kb / 1024) }' "/proc/$pid/status" 2> /dev/null) || continue
      [[ "$mb" -gt "$MEM_MB" ]] || continue
      name=$(cat "/proc/$pid/comm" 2> /dev/null) || continue
      echo "heavy.sh: KILLED $name ($pid): it used $mb MiB of memory, the limit is $MEM_MB" >&2
      kill -KILL "$pid" 2> /dev/null || true
    done < <(ps -eo pid=,ppid= | awk -v top="$1" '
      { parent[$1] = $2 }
      END { for (p in parent) { q = p; for (n = 0; n < 99 && q in parent && q != top; n++) q = parent[q]; if (q == top) print p } }')
  done
}

mkdir -p "$(dirname "$LOCK")"
flock -n "$LOCK" true || echo "heavy.sh: another heavy job runs, waiting for it" >&2
export BCW_HEAVY=1
# $$ stays the job's top process: exec keeps the number
if [[ -r /proc/self/status ]]; then watch_memory $$ > /dev/null & fi
# -o: what the job leaves behind must not keep the lock
exec flock -o "$LOCK" "$@"
