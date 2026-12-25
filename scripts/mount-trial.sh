#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# On a Mac: tries `bcm mount` with macOS's own NFS client on the images that `scripts/images/bundle.sh mount` made on
# Linux. The mounted trees against `bcm list -R` and the manifests, copies with cp and ditto, writes, speed against
# `bcm export`, every way it can end, and what an access does when the server was killed. It goes on after a failure and
# sums up at the end; exit code 1 if anything failed. Mounts only image files, only in its own folder, without root.
# Works with macOS's own bash 3.2 and python3.
# usage: scripts/mount-trial.sh DIR
#        DIR: the folder with bundle/ and large.img.gz
#        (OTHER_USER: a command that runs another as another local user, to see that this one is refused. Unset, that is
#        not tried: to become another user takes rights that this script does not ask for)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -eq 1 && "$1" != -* ]] || { echo "usage: scripts/mount-trial.sh DIR" >&2; exit 2; }
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
[[ "$(uname -s)" = Darwin ]] || die "this mounts with macOS's own NFS client; it needs a Mac"
BUNDLE=$1/bundle
[[ -f "$BUNDLE/index.json" && -f "$1/large.img.gz" ]] || die "$1 is not what scripts/images/bundle.sh mount makes"
"$ROOT/scripts/images/fetch.sh"
build_reader

WORK=$(mktemp -d "$TMPDIR/mount-trial.XXXXXX")
AT=$WORK/at       # where the images are mounted
LOG=$WORK/bcm.log # what the last server said
RESULTS=$WORK/results
mkdir "$AT"
: > "$RESULTS"
SERVER='' # the last server's process
FAILED=0

is_mounted() { mount | grep -qF " on $(cd "$WORK" && pwd -P)/at ("; }

# Nothing stays mounted, and no server runs on, however this ends.
clean_up() {
  [[ -z "$SERVER" ]] || kill -TERM "$SERVER" 2> /dev/null || true
  if is_mounted; then
    sleep 5
    ! is_mounted || umount -f "$AT" || true
  fi
  [[ -z "$SERVER" ]] || kill -KILL "$SERVER" 2> /dev/null || true
  # never into a mount
  if ! is_mounted; then
    chmod -R u+rwx "$WORK" 2> /dev/null || true # copies have the modes of the image
    rm -rf "$WORK"
  fi
}
trap clean_up EXIT

say() { printf '%s\n' "$*" | tee -a "$RESULTS"; }
pass() { say "ok: $*"; }
fail() {
  FAILED=$((FAILED + 1))
  say "FAILED: $*"
}

# within SECONDS COMMAND...: its exit code; 124 if it did not end by then, and it is not waited for.
within() {
  local end=$((SECONDS + $1)) pid
  shift
  "$@" &
  pid=$!
  while kill -0 "$pid" 2> /dev/null; do
    if [[ $SECONDS -ge $end ]]; then
      kill -KILL "$pid" 2> /dev/null || true
      return 124
    fi
    sleep 0.02
  done
  wait "$pid"
}

# try WHAT COMMAND...: passes if it succeeds; shows what it said.
try() {
  local what=$1 status=0
  shift
  within 600 "$@" > "$WORK/out" 2>&1 || status=$?
  if [[ $status -eq 0 ]]; then pass "$what"; else fail "$what: exit code $status"; fi
  tail -n 30 "$WORK/out" | sed 's/^/    /'
}

# show COMMAND...: what it says, to read; its failure is none of ours.
show() {
  local status=0
  echo "  \$ $*"
  within 60 "$@" 2>&1 | head -n 40 | sed 's/^/    /' || status=$?
  [[ $status -eq 0 ]] || echo "    (exit code $status)"
}

# timed WHAT COMMAND...: how long it takes, to about 0.05 s; its output is thrown away.
timed() {
  local what=$1 status=0 took TIMEFORMAT=%R
  shift
  took=$( { time within 900 "$@" > /dev/null 2> "$WORK/err"; } 2>&1) || status=$?
  if [[ $status -eq 0 ]]; then
    say "time: $what: $took s"
  else
    fail "time: $what: exit code $status after $took s: $(head -n 3 "$WORK/err")"
  fi
}

# serve IMAGE [FOLDER]: starts bcm mount and waits until it says that it is ready. With job control, as the shell
# would have it ignore Ctrl-C otherwise.
serve() {
  local end=$((SECONDS + 90)) ready='mounted at'
  [[ $# -eq 2 ]] || ready=/sbin/mount_nfs
  set -m
  "$BCM" mount "$@" > "$LOG" 2>&1 < /dev/null &
  SERVER=$!
  set +m
  while ! grep -qF "$ready" "$LOG"; do
    if ! kill -0 "$SERVER" 2> /dev/null || [[ $SECONDS -ge $end ]]; then
      fail "bcm mount did not start: $(tail -n 5 "$LOG")"
      kill -KILL "$SERVER" 2> /dev/null || true
      SERVER=''
      return 1
    fi
    sleep 0.02
  done
}

# ended WHAT SECONDS [CODE]: that the server ends by itself within that time, with this exit code, and leaves no mount.
ended() {
  local end=$((SECONDS + $2)) status=0
  while kill -0 "$SERVER" 2> /dev/null; do
    if [[ $SECONDS -ge $end ]]; then
      fail "$1: bcm still runs after $2 s"
      tail -n 5 "$LOG"
      kill -KILL "$SERVER" 2> /dev/null || true
      break
    fi
    sleep 0.1
  done
  wait "$SERVER" 2> /dev/null || status=$?
  SERVER=''
  if is_mounted; then
    fail "$1: still mounted"
    umount -f "$AT" || true
  elif [[ $status -ne "${3:-0}" ]]; then
    fail "$1: exit code $status, not ${3:-0}: $(tail -n 5 "$LOG")"
  else
    pass "$1"
  fi
}

stop() {
  kill -INT "$SERVER" 2> /dev/null || true
  ended "Ctrl-C unmounts and ends it ($1)" 60 "${2:-0}"
}

checker() { PATH=/usr/bin:$PATH python3 -I "$ROOT/scripts/images/check.py" "$@"; }

IMAGE=''
SHA=''
# row ROW: its image, unpacked, in IMAGE
row() {
  mkdir "$WORK/$1"
  IMAGE=$(checker unpack "$BUNDLE" "$1" "$WORK/$1")
  SHA=$(shasum -a 256 "$IMAGE")
}
unchanged() {
  if [[ "$(shasum -a 256 "$IMAGE")" = "$SHA" ]]; then pass "$1: the image is unchanged"; else fail "$1: IMAGE CHANGED"; fi
  rm -f "$IMAGE"
}

# listing: `bcm list -R` of IMAGE in $WORK/list; exit code 6 is right for the damaged row
listing() { "$BCM" list -R "$IMAGE" > "$WORK/list" 2> /dev/null || [[ $? -eq 6 ]]; }
compared() { checker mounted "$BUNDLE" "$@" < "$WORK/list"; }

say "macOS $(sw_vers -productVersion) $(uname -m), $("$BCM" version), not optimized"

echo "== each tree as mounted"
for name in v1.40-plain names casefold symlinks snapshots damaged-dirent; do
  row "$name"
  listing
  code=0
  [[ $name != damaged-dirent ]] || code=6
  if serve "$IMAGE" "$AT"; then
    try "$name: the mounted tree is right" compared "$name" "$AT"
    case $name in
      v1.40-plain)
        show mount
        show nfsstat -m "$AT"
        show df -h "$AT"
        show ls -la "$AT"
        show mdutil -s "$AT"
        # What Finder sees; without a screen or the permission for it this fails.
        show osascript -e "tell application \"Finder\" to get name of every item of (POSIX file \"$AT\" as alias)"
        mkdir "$WORK/cp" "$WORK/ditto"
        within 600 cp -R "$AT/" "$WORK/cp" || say "note: cp -R: exit code $?"
        try "cp -R copies all of it" compared "$name" "$WORK/cp" --copy
        within 600 ditto "$AT" "$WORK/ditto" || say "note: ditto: exit code $?"
        try "ditto copies all of it" compared "$name" "$WORK/ditto" --copy

        file=$AT/files/size-65537.bin
        writes=0
        for change in "touch '$AT/new'" "mkdir '$AT/new'" "echo x >> '$file'" "rm -f '$file'" "mv '$file' '$AT/new'" \
          "chmod 600 '$file'" "touch '$file'" "ln '$file' '$AT/new'" "ln -s x '$AT/new'" "xattr -w user.x y '$file'" \
          "rmdir '$AT/files'" "touch '$AT/.DS_Store'"; do
          if within 60 /bin/bash -c "$change" > "$WORK/out" 2>&1; then
            fail "a write did not fail: $change"
          elif grep -q 'Read-only file system' "$WORK/out"; then
            writes=$((writes + 1))
          else
            fail "a write failed with something else: $change: $(cat "$WORK/out")"
          fi
        done
        say "note: $writes of 12 writes got: Read-only file system"

        if [[ -n "${OTHER_USER:-}" ]]; then
          chmod 755 "$WORK" # so that only the mount keeps the other one out
          # shellcheck disable=SC2086 # a command and its arguments
          if within 60 $OTHER_USER ls "$WORK" > /dev/null 2>&1; then
            for refused in "ls '$AT/'" "cat '$file'"; do
              # shellcheck disable=SC2086
              if within 60 $OTHER_USER /bin/bash -c "$refused" > "$WORK/out" 2>&1; then
                fail "another user is not refused: $refused"
              else
                pass "another user is refused: $refused: $(head -n 1 "$WORK/out")"
              fi
            done
            socket=$(mount | sed -n 's/^<\(.*\)>:.* on .*mount-trial.*/\1/p')
            # shellcheck disable=SC2086
            if [[ -z "$socket" ]]; then
              fail "no socket in the output of mount"
            elif [[ ! -S "$socket" ]]; then
              fail "no socket at $socket"
            elif within 60 $OTHER_USER nc -U "$socket" < /dev/null > "$WORK/out" 2>&1; then
              fail "another user reaches the socket"
            elif grep -q 'Permission denied' "$WORK/out"; then
              pass "another user does not reach the socket: Permission denied"
            else
              fail "another user at the socket: $(head -n 1 "$WORK/out")"
            fi
          else
            say "note: not tried as another user, who does not even get to $WORK"
          fi
        else
          say "note: not tried as another user: no OTHER_USER"
        fi

        # Ctrl-C while a file is open
        exec 9< "$file"
        kill -INT "$SERVER" 2> /dev/null || true
        sleep 5
        if grep -q 'still in use' "$LOG" && kill -0 "$SERVER" 2> /dev/null; then
          pass "Ctrl-C while a file is open does not unmount"
        else
          fail "Ctrl-C while a file is open: $(tail -n 3 "$LOG")"
        fi
        if [[ -n "$SERVER" ]] && kill -INT "$SERVER" 2> /dev/null; then ended "the second Ctrl-C ends it in any case" 60; fi
        exec 9<&-
        ;;
      names) show ls -la "$AT/n" ;;
      damaged-dirent) show ls -la "$AT/mixed" ;;
    esac
    [[ -z "$SERVER" ]] || stop "$name" "$code"
  fi
  unchanged "$name"
done

echo "== other ways to end it"
row smoke
if serve "$IMAGE" "$AT"; then
  within 60 umount "$AT" || fail "umount: exit code $?"
  ended "umount from outside ends it" 30
fi
if serve "$IMAGE" "$AT"; then
  within 60 diskutil unmount "$AT" || fail "diskutil unmount: exit code $?"
  ended "diskutil unmount, as Finder's eject, ends it" 30
fi
if serve "$IMAGE" "$AT"; then
  kill -TERM "$SERVER" 2> /dev/null || true
  ended "SIGTERM unmounts and ends it" 60
fi
unchanged smoke

echo "== speed: each time with a new server and a new mount"
# speed WHAT COMMAND...
speed() {
  serve "$IMAGE" "$AT" || return 0
  timed "$@"
  stop "$1"
}
row big-dir
timed "5000 files: bcm list -R" "$BCM" list -R "$IMAGE"
timed "5000 files: bcm export" "$BCM" export "$IMAGE" "$WORK/export"
speed "5000 files: names (ls -f)" ls -f "$AT/big"
speed "5000 files: attributes (ls -l)" ls -l "$AT/big"
speed "5000 files: all read (tar)" tar -cf - -C "$AT" .
speed "5000 files: all copied (ditto)" ditto "$AT" "$WORK/ditto-big"
unchanged big-dir
rm -rf "$WORK/export" "$WORK/ditto-big"

IMAGE=$WORK/large.img
gunzip -c "$1/large.img.gz" > "$IMAGE"
SHA=$(shasum -a 256 "$IMAGE")
timed "256 MiB: bcm cat" "$BCM" cat "$IMAGE" large.bin
timed "256 MiB: bcm export" "$BCM" export "$IMAGE" "$WORK/export"
speed "256 MiB: cat" cat "$AT/large.bin"
speed "256 MiB: ditto" ditto "$AT/large.bin" "$WORK/large.copy"
try "the large file is copied right" cmp "$WORK/export/large.bin" "$WORK/large.copy"
rm -rf "$WORK/export" "$WORK/large.copy"
# The command that bcm prints without a folder, with other options
for size in 32768 262144 1048576; do
  serve "$IMAGE" || continue
  command=$(grep -m 1 '^/sbin/mount_nfs ' "$LOG")
  command=${command%\'FOLDER\'}\'$AT\'
  if within 60 /bin/bash -c "${command/rsize=1048576/rsize=$size}"; then
    timed "256 MiB: cat with rsize=$size" cat "$AT/large.bin"
    within 60 umount "$AT" || fail "umount: exit code $?"
    ended "a mount by hand ends it (rsize=$size)" 30
  else
    fail "the command that bcm printed: exit code $?: $command"
    kill -TERM "$SERVER" 2> /dev/null || true
    ended "SIGTERM without a mount" 30
  fi
done

echo "== the server is killed while mounted"
if serve "$IMAGE" "$AT"; then
  head -c 1000 "$AT/large.bin" > /dev/null
  kill -KILL "$SERVER"
  wait "$SERVER" 2> /dev/null || true
  SERVER=''
  for access in "ls -la '$AT'" "tail -c 1000 '$AT/large.bin'" "ls '$AT/lost+found'"; do
    before=$SECONDS status=0
    within 200 /bin/bash -c "$access" > "$WORK/out" 2>&1 || status=$?
    say "note: after the kill: $access: exit code $status after $((SECONDS - before)) s: $(tail -n 1 "$WORK/out")"
    [[ $status -ne 124 ]] || fail "an access hangs after the server was killed"
  done
  if is_mounted; then
    before=$SECONDS status=0
    within 200 umount -f "$AT" || status=$?
    say "note: after the kill: umount -f: exit code $status after $((SECONDS - before)) s"
  else
    say "note: after the kill macOS has unmounted it by itself"
  fi
  ! is_mounted || fail "still mounted after the kill and umount -f"
fi
unchanged "the large file"

echo "== summary"
cat "$RESULTS"
# On GitHub a job's log needs a login, its annotations do not.
if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
  printf '::notice title=mount-trial::%s\n' "$(sed 's/%/%25/g' "$RESULTS" | awk '{printf "%s%%0A", $0}')"
fi
[[ $FAILED -eq 0 ]] || die "$FAILED failed"
echo "mount-trial: ok"
