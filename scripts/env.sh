# shellcheck shell=bash
# SPDX-License-Identifier: GPL-2.0-only
# For cargo by hand in the dev container. Source it, from bash or zsh, inside this repository or its engine clone:
#   . scripts/env.sh
# Output and temporary files then go below /var/tmp/macbcachefs, the shell runs at the lowest priority, and its
# `cargo` waits for any other heavy job (scripts/heavy.sh).
macbcachefs_env() {
  local top
  top=$(git rev-parse --show-toplevel) || return 1
  [[ "${top##*/}" != bcachefs-tools ]] || top=${top%/*}
  [[ -f "$top/UPSTREAM" && -f "$top/scripts/heavy.sh" ]] ||
    { echo "env.sh: $top is not a macosbcachefs checkout" >&2; return 1; }
  renice -n 19 -p $$ > /dev/null && ionice -c 3 -p $$ || return 1
  export MACBCACHEFS_TOP=$top
  export CARGO_TARGET_DIR=/var/tmp/macbcachefs/target-linux TMPDIR=/var/tmp/macbcachefs/tmp
  export GIT_PAGER=cat GIT_EDITOR=true
  mkdir -p "$TMPDIR"
}
cargo() { "$MACBCACHEFS_TOP/scripts/heavy.sh" cargo "$@"; }
macbcachefs_env
