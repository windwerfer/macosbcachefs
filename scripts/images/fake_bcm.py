#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""A stand-in for bcm in test_check.py: answers from the folder $FAKE_BCM/ROW.json that the test wrote, not from
the image. $FAKE_BCM/lies.json holds the wrong answers to give."""

import json
import os
import re
import shutil
import signal
import sys
import time

STATE = os.environ["FAKE_BCM"]
REFUSED = 4


def load(name):
    with open(os.path.join(STATE, name), encoding="utf-8") as f:
        return json.load(f)


def unescape(text):
    return re.sub(rb"\\x([0-9a-f]{2})", lambda m: bytes([int(m[1], 16)]), text.encode())


def export(entries, out):
    """The @entries made in @out; a pipe is only counted."""
    pipes, dirs = 0, []
    for e in [{"path": "", "kind": "d", "perm": 0o755, "mtime": "1.0"}] + entries:
        path = os.path.join(os.fsencode(out), unescape(e["path"]))
        if e["kind"] == "d":
            os.makedirs(path)
            dirs.append((path, e))
        elif e["kind"] == "f":
            shutil.copyfile(os.path.join(STATE, "blobs", e["sha256"]), path)
        elif e["kind"] == "l":
            os.symlink(unescape(e["target"]), path)
        else:
            pipes += 1
            continue
        if e["kind"] != "d":
            stamp(path, e)
    for path, e in reversed(dirs):
        stamp(path, e)
    return "%d special file%s left out\n" % (pipes, "" if pipes == 1 else "s") if pipes else ""


def stamp(path, e):
    if e["kind"] != "l":
        os.chmod(path, e["perm"] & 0o777)
    sec, nsec = e["mtime"].split(".")
    os.utime(path, ns=(0, int(sec) * 10**9 + int(nsec)), follow_symlinks=False)


def answer(command, args, secret):
    """(exit code, output, messages), all right for the row."""
    if command == "version":
        return 0, b"fake 1\n", ""
    images = args.pop(0).split(":")
    row = load(re.sub(r"(-\d+)?\.img$", "", os.path.basename(images[0])) + ".json")
    if command == "show-super":
        return 0, (row["super"] * len(images)).encode(), ""
    if row["refusal"]:
        return row["refusal"][0], b"", row["refusal"][1]
    if len(images) != row["images"]:
        return REFUSED, b"", "a member is missing"
    if row["secret"] and secret != row["secret"].encode():
        return REFUSED, b"", "wrong passphrase"
    code, says = row["code"], row["says"]
    if command == "list":
        return code, row["listing"].encode(), says
    if command == "subvolumes":
        return code, row["subvolumes"].encode(), says
    if command == "export":
        return code, b"", says + row["says_export"] + export(row["export"] or row["entries"], args[0])
    if command == "rescue":
        return code, b"", row["saved"] + export(row["rescue"], args[0])
    if args[0] in row["cats"]:
        code, sha = row["cats"][args[0]]
        if not sha:
            return code, b"", says
        with open(os.path.join(STATE, "blobs", sha), "rb") as f:
            return code, f.read(), says
    if row["code"] and args[0] in says:
        return code, b"", says
    for e in row["entries"]:
        if e["kind"] == "f" and (e["path"] == args[0] or row["casefold"] and
                                 unescape(e["path"]).decode().casefold() == unescape(args[0]).decode().casefold()):
            with open(os.path.join(STATE, "blobs", e["sha256"]), "rb") as f:
                return 0, f.read(), says
    return 5, b"", "not found"


def main():
    command, args = sys.argv[1], [a for a in sys.argv[2:] if a not in ("-R", "--rescue")]
    if "--rescue" in sys.argv:
        command = "rescue"
    first, last = args[0] if args else "", args[-1] if args else ""
    code, out, err = answer(command, list(args), sys.stdin.buffer.read())
    for lie in load("lies.json"):
        if lie["command"] != command or not re.search(lie.get("args", ""), " ".join(args)):
            continue
        code = lie.get("code", code)
        if "out" in lie:
            out = re.sub(lie["out"][0].encode(), lie["out"][1].encode(), out, count=1, flags=re.S | re.M)
        err = lie.get("err", err)
        if "tree" in lie:  # Python, with the export's folder as d
            exec(lie["tree"], {"os": os, "d": last})
        if "write" in lie:
            with open(first, "ab") as f:
                f.write(b"!")
        if "hang" in lie:
            time.sleep(600)
        if "crash" in lie:
            os.kill(os.getpid(), signal.SIGABRT)
    sys.stderr.write(err)
    sys.stdout.buffer.write(out)
    sys.stdout.flush()
    sys.exit(code)


main()
