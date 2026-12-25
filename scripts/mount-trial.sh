#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# On a Mac: tries `bcm mount` with macOS's own NFS client on the images that `scripts/images/bundle.sh mount` made on
# Linux. The mounted trees against `bcm list -R` and the manifests, copies with cp and ditto, writes, every way it can
# end, all that with a debug build; then with an optimized one speed against `bcm export`, and what an access does when
# the server was killed. It goes on after a failure and sums up at the end; exit code 1 if anything failed. Mounts only image files, only in its own folder, without root.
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
build_reader release
FAST=$BCM
build_reader debug
# The program itself: /usr/bin/python3 only looks for it, which another user may not be able to
PYTHON=$(/usr/bin/python3 -I -c 'import sys; print(sys.executable)')

WORK=$(mktemp -d "$TMPDIR/mount-trial.XXXXXX")
AT=$WORK/at       # where the images are mounted
LOG=$WORK/bcm.log # what the last server said
RESULTS=$WORK/results
mkdir "$AT"
: > "$RESULTS"
SERVER='' # the last server's process
FIRST=''  # one before it that still runs
FAILED=0

is_mounted() { mount | grep -qF " on $(cd "$WORK" && pwd -P)/at ("; }

# Nothing stays mounted, and no server runs on, however this ends.
clean_up() {
  [[ -z "$FIRST" ]] || kill -KILL "$FIRST" 2> /dev/null || true
  [[ -z "$SERVER" ]] || kill -CONT "$SERVER" 2> /dev/null || true # it may be stopped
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

# connect SOCKET [COMMAND...]: "connected", or the name of the error; COMMAND... runs it as another user.
connect() {
  local socket=$1
  shift
  within 60 ${1+"$@"} "$PYTHON" -I -c 'import errno, socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(30)
try:
    s.connect(sys.argv[1])
    print("connected")
except OSError as e:
    print(errno.errorcode.get(e.errno, repr(e)))' "$socket" 2>&1 | tail -n 1
}

# noticed ENTRY COMMAND: whether a program that meets ENTRY, which gives an error, says so. That is up to macOS.
noticed() {
  local status=0 named='does not name'
  within 60 /bin/bash -c "$2" > "$WORK/out" 2>&1 || status=$?
  ! grep -qF "$1" "$WORK/out" || named=names
  say "note: $2: exit code $status, its output $named $1"
}

# names ENTRY COMMAND: fails unless COMMAND succeeds and its output names ENTRY
names() {
  local status=0
  within 60 /bin/bash -c "$2" > "$WORK/out" 2>&1 || status=$?
  if [[ $status -eq 0 ]] && grep -qF "$1" "$WORK/out"; then
    pass "$2 names $1"
  else
    fail "$2: exit code $status, and it has to succeed and name $1: $(tail -n 3 "$WORK/out")"
  fi
}

# refuses ENTRY COMMAND: fails unless COMMAND ends with an error by itself and its output names ENTRY
refuses() {
  local status=0
  within 60 /bin/bash -c "$2" > "$WORK/out" 2>&1 || status=$?
  if [[ $status -ne 0 && $status -ne 124 ]] && grep -qF "$1" "$WORK/out"; then
    pass "$2 ends with exit code $status and names $1: $(tail -n 1 "$WORK/out")"
  else
    fail "$2: exit code $status, and it has to fail and name $1: $(tail -n 3 "$WORK/out")"
  fi
}

# calls BEFORE: how many calls of each kind macOS's client made since nfsstat wrote the file BEFORE
calls() {
  nfsstat -c -3 -f JSON 2> /dev/null | "$PYTHON" -I -c 'import json, sys
def counts(o):
    if isinstance(o, dict):
        for k, v in o.items():
            found = {n: int(c) for n, c in v.items()} if k == "NFSv3 RPC Counts" else counts(v)
            if found:
                return found
with open(sys.argv[1]) as f:
    before = counts(json.load(f))
after = counts(json.load(sys.stdin))
print(", ".join("%s %d" % (n, after[n] - before[n]) for n in after if after[n] != before[n]))' "$1" 2> /dev/null ||
    echo "not known"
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

# measured WHAT COMMAND...: timed, on a mount that is new; and the calls it took, and the server's processor time
measured() {
  nfsstat -c -3 -f JSON > "$WORK/before" 2> /dev/null || true
  timed "$@"
  say "note: $1: calls: $(calls "$WORK/before"); processor time of bcm: $(ps -o time= -p "$SERVER" | tr -d ' ')"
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
  case $name in
    damaged-dirent) code=6 ;;
    symlinks) code=7 ;; # the link that macOS would cut
    *) code=0 ;;
  esac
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
            if [[ -z "$socket" ]]; then
              fail "no socket in the output of mount"
            else
              # The server takes several connections, so this one does not disturb macOS's
              mine=$(connect "$socket" || true)
              # shellcheck disable=SC2086
              theirs=$(connect "$socket" $OTHER_USER || true)
              if [[ "$mine" != connected ]]; then
                fail "its own user does not reach the socket, so this shows nothing: $mine; another user: $theirs"
              elif [[ "$theirs" = EACCES || "$theirs" = EPERM ]]; then
                pass "another user does not reach the socket: $theirs; its own user does"
              else
                fail "another user at the socket: $theirs"
              fi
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
      casefold)
        # No name of a folder that ignores case; bcm's exit code, 0, shows that it is not called damage
        while IFS= read -r folder; do
          if within 60 ls "$folder/a"$'\xff' > "$WORK/out" 2>&1; then
            fail "a name that is not UTF-8 is there: $folder"
          elif LC_ALL=C grep -q 'No such file' "$WORK/out"; then # C: the line holds the byte 0xff
            pass "a name that is not UTF-8 is not there: ${folder#"$AT"}"
          else
            fail "a name that is not UTF-8: $(tail -n 1 "$WORK/out")"
          fi
        done < <(find "$AT" -type d)
        ;;
      symlinks)
        noticed long-target "cp -R '$AT/symlinks' '$WORK/cp-links'"
        noticed long-target "ditto '$AT/symlinks' '$WORK/ditto-links'"
        ;;
      damaged-dirent)
        show ls -la "$AT/mixed"
        # Its entry `ghost` leads to nothing (docs/gaps.md, G46)
        for way in "ls '$AT/mixed'" "ls -la '$AT/mixed'" "ls -f '$AT/mixed'" "find '$AT/mixed'"; do names ghost "$way"; done
        # Of tar's messages only those of -v have the name (docs/pitfalls.md)
        for way in "cat '$AT/mixed/ghost'" "cp -R '$AT/mixed' '$WORK/cp-mixed'" "ditto '$AT/mixed' '$WORK/ditto-mixed'" \
          "tar -cvf /dev/null -C '$AT' mixed"; do
          refuses ghost "$way"
        done
        noticed ghost "tar -cf /dev/null -C '$AT' mixed"
        ;;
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
if serve "$IMAGE" "$AT"; then
  within 60 umount -f "$AT" || fail "umount -f: exit code $?"
  ended "umount -f from outside is noticed" 30 3
  if grep -q 'no longer mounted' "$LOG"; then pass "and said"; else fail "it is not said: $(tail -n 3 "$LOG")"; fi
fi
# A server whose mount is gone leaves another one at the same folder alone. It is stopped until that is there.
LOG=$WORK/first.log
if serve "$IMAGE" "$AT"; then
  FIRST=$SERVER
  within 60 umount -f "$AT" || fail "umount -f: exit code $?"
  kill -STOP "$FIRST" 2> /dev/null || fail "the first server has ended already"
  LOG=$WORK/bcm.log
  if serve "$IMAGE" "$AT"; then
    kill -TERM "$FIRST" 2> /dev/null || true
    kill -CONT "$FIRST" 2> /dev/null || true
    end=$((SECONDS + 30))
    while kill -0 "$FIRST" 2> /dev/null && [[ $SECONDS -lt $end ]]; do sleep 0.1; done
    if kill -0 "$FIRST" 2> /dev/null; then fail "the first server still runs after 30 s"; fi
    if is_mounted && kill -0 "$SERVER" 2> /dev/null && within 60 ls "$AT" > /dev/null; then
      pass "a server whose mount is gone leaves another mount at its folder alone"
    else
      fail "a server whose mount is gone ended another's: $(tail -n 3 "$WORK/first.log")"
    fi
    stop "the second mount at a folder"
  fi
  kill -KILL "$FIRST" 2> /dev/null || true
  FIRST=''
fi
LOG=$WORK/bcm.log
unchanged smoke

echo "== ended before it is mounted"
row encrypted
cat > "$WORK/at_prompt.py" << 'EOF'
# at_prompt.py HOW BCM IMAGE FOLDER: bcm mount in a terminal of its own, ended while it asks for the passphrase
import os, pty, select, signal, subprocess, sys, time
how, *command = sys.argv[1:]
pid, tty = pty.fork()
if not pid:
    # the shell outlives Ctrl-C, to say how bcm ended and what the terminal is like then
    shell = 'trap : INT; "$0" mount "$1" "$2"; echo "exit=$?"; stty -a; echo done=yes'
    os.execv("/bin/sh", ["sh", "-c", shell] + command)
said, start, sent = b"", time.monotonic(), None
while time.monotonic() < (sent or start) + 30 and b"done=yes" not in said:
    if not select.select([tty], [], [], 1)[0]:
        continue
    try:
        more = os.read(tty, 4096)
    except OSError:
        break
    if not more:
        break
    said += more
    if sent is None and b"Enter passphrase" in said:
        time.sleep(1)
        if how == "Ctrl-C":
            os.write(tty, b"\x03")
        else:
            child = subprocess.run(["pgrep", "-P", str(pid)], stdout=subprocess.PIPE, check=True).stdout
            os.kill(int(child), getattr(signal, how))
        sent = time.monotonic()
text = said.decode("utf-8", "replace")
print(text)
took = time.monotonic() - (sent or start)
exits = [w for w in text.split() if w.startswith("exit=")]
if how == "Ctrl-C":
    ended = exits not in ([], ["exit=0"])  # by the signal, or first with the prompt's own error
else:
    ended = exits == ["exit=%d" % (128 + getattr(signal, how))]
echoes = "echo" in text.replace(";", " ").split()
good = sent is not None and took < 5 and ended and echoes
print("%s: %s after %.1f s, echo %s" % ("good" if good else "bad", " ".join(exits), took, "on" if echoes else "off"))
sys.exit(not good)
EOF
for how in Ctrl-C SIGTERM SIGHUP; do
  status=0
  within 90 "$PYTHON" -I "$WORK/at_prompt.py" "$how" "$BCM" "$IMAGE" "$AT" > "$WORK/out" 2>&1 || status=$?
  if [[ $status -eq 0 ]]; then
    pass "$how at the prompt for the passphrase ends it, and the terminal echoes: $(tail -n 1 "$WORK/out")"
  else
    fail "$how at the prompt for the passphrase: exit code $status: $(tail -n 20 "$WORK/out")"
  fi
done
! is_mounted || fail "mounted without a passphrase"
unchanged encrypted

BCM=$FAST
say "from here on optimized: $("$BCM" version)"
echo "== speed: each time with a new server and a new mount"
# speed WHAT COMMAND...
speed() {
  serve "$IMAGE" "$AT" || return 0
  measured "$@"
  stop "$1"
}
# speed_by_hand RSIZE WHAT COMMAND...: with the command that bcm prints without a folder, and another rsize
speed_by_hand() {
  local size=$1 what="$2 with rsize=$1" command
  shift 2
  serve "$IMAGE" || return 0
  command=$(grep -m 1 '^/sbin/mount_nfs ' "$LOG")
  command=${command%\'FOLDER\'}\'$AT\'
  if within 60 /bin/bash -c "${command/rsize=262144/rsize=$size}"; then
    measured "$what" "$@"
    within 60 umount "$AT" || fail "umount: exit code $?"
    ended "a mount by hand ends it ($what)" 30
  else
    fail "the command that bcm printed: exit code $?: $command"
    kill -TERM "$SERVER" 2> /dev/null || true
    ended "SIGTERM without a mount" 30
  fi
}
row big-dir
timed "5000 files: bcm list -R" "$BCM" list -R "$IMAGE"
timed "5000 files: bcm export" "$BCM" export "$IMAGE" "$WORK/export"
speed "5000 files: names (ls -f)" ls -f "$AT/big"
speed "5000 files: attributes (ls -l)" ls -l "$AT/big"
speed "5000 files: all read (tar)" tar -cf - -C "$AT" .
speed "5000 files: all copied (ditto)" ditto "$AT" "$WORK/ditto-big"
# macOS takes a buffer of rsize for each file, however small
for size in 32768 262144; do speed_by_hand "$size" "5000 files: all read (tar)" tar -cf - -C "$AT" .; done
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
rm -f "$WORK/large.copy"

# A disk that has to start: no answer for 20 s in the middle of a file
if serve "$IMAGE" "$AT"; then
  before=$SECONDS status=0 waited=no
  cp "$AT/large.bin" "$WORK/large.copy" 2> "$WORK/err" &
  copy=$!
  while kill -0 "$copy" 2> /dev/null && [[ ! -s "$WORK/large.copy" ]]; do sleep 0.01; done
  kill -STOP "$SERVER"
  sleep 20
  ! kill -0 "$copy" 2> /dev/null || waited=yes
  kill -CONT "$SERVER"
  while kill -0 "$copy" 2> /dev/null && [[ $((SECONDS - before)) -lt 300 ]]; do sleep 0.1; done
  if kill -0 "$copy" 2> /dev/null; then
    fail "a copy still waits after $((SECONDS - before)) s, 20 of them without an answer"
    kill -KILL "$copy" 2> /dev/null || true
  else
    wait "$copy" || status=$?
    if [[ $status -ne 0 ]]; then
      fail "a copy with 20 s without an answer: exit code $status after $((SECONDS - before)) s: $(head -n 3 "$WORK/err")"
    elif [[ $waited = no ]]; then
      fail "a copy with 20 s without an answer: it was done before, so this shows nothing"
    else
      try "a copy with 20 s without an answer is right, after $((SECONDS - before)) s" \
        cmp "$WORK/export/large.bin" "$WORK/large.copy"
    fi
  fi
  is_mounted || fail "no longer mounted after 20 s without an answer"
  stop "20 s without an answer"
fi
rm -rf "$WORK/export" "$WORK/large.copy"
for size in 32768 262144 1048576; do speed_by_hand "$size" "256 MiB: cat" cat "$AT/large.bin"; done

echo "== the server is killed while mounted"
# killed: a mount without a server
killed() {
  serve "$IMAGE" "$AT" || return 1
  head -c 1000 "$AT/large.bin" > /dev/null
  kill -KILL "$SERVER"
  wait "$SERVER" 2> /dev/null || true
  SERVER=''
}
if killed; then
  for access in "ls -la '$AT'" "tail -c 1000 '$AT/large.bin'" "ls '$AT/lost+found'"; do
    before=$SECONDS status=0
    within 300 /bin/bash -c "$access" > "$WORK/out" 2>&1 || status=$?
    say "note: after the kill: $access: exit code $status after $((SECONDS - before)) s: $(tr '\n' '|' < "$WORK/out")"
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
# Does macOS give it up by itself? deadtimeout is 120 s. Something has to ask, or nobody notices.
if killed; then
  before=$SECONDS
  while is_mounted && [[ $((SECONDS - before)) -lt 300 ]]; do
    within 60 ls "$AT" > /dev/null 2>&1 || true
    sleep 2
  done
  if is_mounted; then
    say "note: after the kill, with an access every few seconds: still mounted after $((SECONDS - before)) s"
    within 60 umount -f "$AT" || fail "umount -f after the kill: exit code $?"
  else
    say "note: after the kill, with an access every few seconds: macOS unmounted it by itself within $((SECONDS - before)) s"
  fi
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
