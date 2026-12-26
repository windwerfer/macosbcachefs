#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Checks bcm on real bcachefs images (docs/test-images.md).

  check.py bundle OUT BCM BCACHEFS --profile P...  on Linux, for bundle.sh: build the images, pack them into OUT, check
                                                   bcm on them, record its answers in OUT
  check.py check-bundle BUNDLE BCM                 on any computer: every answer against the generator's manifests and
                                                   the recorded ones; runs no program but bcm
  check.py unpack BUNDLE ROW DIR                   the image of ROW into DIR; its path on stdout
  check.py mounted BUNDLE ROW DIR [--copy]         for mount-trial.sh: whether DIR, where ROW is mounted, or a copy of
                                                   that, holds what `bcm list -R` on stdin and the manifest say

Exit codes: 0 all right, 1 a failure (each is named), 2 usage. Standard library only, Python 3.9 or newer, no root.
The manifests are read by the modules of bcachefs-test-images, which scripts/images/fetch.sh gets.
"""

import argparse
import collections
import contextlib
import errno
import gzip
import hashlib
import json
import os
import re
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import zlib

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
OURS = "/var/tmp/macbcachefs"  # scripts/lib.sh: OUT
GENERATOR = OURS + "/test-images"  # scripts/lib.sh: IMAGES_REPO
BTI = GENERATOR + "/bti"
sys.path.insert(0, os.path.join(GENERATOR, "lib"))
try:
    from bti import manifest, rows
    from bti.manifest import esc, unesc
except ImportError:
    sys.exit("check.py: no bcachefs-test-images in %s; run scripts/images/fetch.sh" % GENERATOR)

ANSWERS = "answers.json"
SCHEMA = 1
IMAGE = "{image}"  # stands for a row's image files in a command
LOST_FOUND = b"lost+found"  # the root's: format makes it, so no manifest has it
SKIPPED = re.compile(rb"bcm-skipped(-\d+)?\.txt")  # the list of what an export left out
LISTED = ("kind", "perm", "size", "mtime", "target")  # what a listing says of an entry
SYSTEM = "macos" if sys.platform == "darwin" else "linux"  # the WHEN of expected.tsv
COMPOSED, DECOMPOSED = "\u00e9".encode(), "e\u0301".encode()  # two spellings of one letter
SPECIAL = "pcbs"  # the kinds an export leaves out, and counts
NOT_READ = re.compile(rb"^bcm: not read: /(.*?): ", re.M)
# a line of an export that names something: on stderr, or without "bcm: " in the list of what is not there
NAMED = re.compile(rb"^(?:bcm: )?(not read|not verified|not written|left out|too large|not supported|note): /(.*?): (.*)$", re.M)
FOLDER_ONLY = b"the mode and the time of this folder may be wrong"  # said of a folder that is made with all in it
MAX_NAMED = 100  # lines of a kind on stderr (crates/bcm/src/report.rs); the list has them all
# The numbers in the last words of an export (crates/bcm/src/ending.rs), each left out if it is 0
COUNTS = {
    "files copied": rb"(\d+) files? copied",
    "links copied": rb"(\d+) links? copied",
    "damaged files skipped": rb"(\d+) damaged files? skipped",
    "damaged files saved": rb"(\d+) damaged files? saved as NAME\.incomplete",
    "unverified files skipped": rb"(\d+) files? skipped that cannot be verified",
    "unverified files saved": rb"(\d+) files? saved with \.unverified in",
    "folders that may hold more": rb"(\d+) folders? that may hold more",
    "folders not verified": rb"(\d+) folders? whose mode and time cannot be verified",
    "good files left out": rb"(\d+) good files? left out",
}
DELETED = re.compile(rb"^(\d+ (?:\S+,)?deleted \d+ \d+) .*$", re.M)  # its path is only a remark
SPECIAL_COUNT = re.compile(rb"\b(\d+) special files? ")

# bcm's exit codes (crates/bcm-core/src/error.rs); any other is a crash
OK, OPEN, NOT_FOUND, READ = 0, 4, 5, 6
OLDER_STATE = b"this is an older state of the image"  # crates/bcm/src/damage.rs
UNSAFE = b"This disk was not removed safely"  # crates/bcm/src/left.rs
CLEAN = (OK, 2, 3, OPEN, NOT_FOUND, READ, 7, 8)

# Rows that must be refused, or fail: the exit code of every command that opens the filesystem, and its message
REFUSED = {
    "future-incompat": (OPEN, b"incompatible version"),
    "future-major": (OPEN, b"Unsupported superblock version"),
    "unknown-incompat": (OPEN, b"incompatible feature bit 62"),
    "unknown-incompat-hi": (OPEN, b"incompatible feature bit 64"),
    "clean-bit-cleared": (READ, b"the image is damaged"),
    "scrypt-huge": (OPEN, b"scrypt parameters"),
}
# Changed copies that are read like the row they are made from, and what bcm says about them
ACCEPTED = {"future-minor-ok": b"Version downgrade required"}
# Damaged rows, and what cannot be read there: all else is given, that is named, and the exit code is READ
DAMAGED = {"dangling-subvol": b"keep", "subvol-loop": b"vol/x/back", "drop-subvol": b"snaps",
           "damaged-dirent": b"mixed/ghost"}
# A healthy entry that a mount lists and cannot give, and the error: macOS would cut the target (docs/pitfalls.md)
NOT_MOUNTED = {"symlinks": (b"symlinks/long-target", "ENAMETOOLONG")}
# What a mount shows of a damaged entry, whose opening fails (nfs.rs)
STAND_IN = {"kind": "f", "perm": 0, "size": 1, "mtime": "0.000000000"}
# Damaged rows of which every difference from the undamaged tree is a line of expected.tsv: the exit code is READ
PLANNED = ("wrong-entries", "cut-off", "cut-off-clean", "damaged-inodes")
IN_NODE = "damaged-inodes"  # there also: what has its inode in the damaged node (damaged.tsv) cannot be verified
RESCUED = PLANNED + ("trust",)  # rows on which export --rescue is tried; trust is their undamaged tree

CATS = 40  # files of a row read by cat, evenly spread: each opens the image again
PLANNED_CATS = 10  # of trust, and of a PLANNED row besides those with a line in expected.tsv
LOCKED_CATS = 5  # of an encrypted row, where each open derives the key again
MIN_SUPER_LINES = 20  # a shorter show-super of upstream's is an error message
MAX_HANGS = 3  # rows; after that the rest is not asked: each would wait for the limit again
MAX_SHOWN = 60  # failures printed
MAX_FILE = 256 << 20  # bytes bcm may write to one file; the largest in any row has 7 MB
MAX_MEMORY = 2 << 30  # bytes of memory bcm may hold; not of address space, of which the engine reserves gigabytes
MAX_SAID = 4 << 20  # bytes of bcm's messages that are read
BLOCK = 1 << 20


class Crash(Exception):
    """bcm ended by a signal, or with an exit code that is none of its own."""
    kind = "crash"


class TooMuchMemory(Crash):
    """bcm held more memory than the limit."""
    kind = "memory"


class Hang(Exception):
    """bcm did not end within the limit."""


class BadBundle(Exception):
    """The bundle is damaged, incomplete, or not of the pinned generator."""


Answer = collections.namedtuple("Answer", "code out err size sha256")  # out: None when only its size and hash count


def tail(err, lines=6):
    return " | ".join(err.decode(errors="replace").splitlines()[-lines:])[-600:]


def said(err):
    err.seek(0)
    return err.read(MAX_SAID)


def limit_files():
    resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_FILE, MAX_FILE))


def stacks(pid):
    """The stacks of the hung process @pid, where macOS's sample(1) gives them."""
    if not shutil.which("sample"):
        return ""
    try:
        r = subprocess.run(["sample", str(pid), "2", "-mayDie"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                           timeout=60)
    except subprocess.TimeoutExpired:
        return "\nsample(1) gave no stacks"
    return "\n" + r.stdout.decode(errors="replace")


def resident(pid):
    """The bytes of memory that process @pid holds; 0 if it ended."""
    r = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return int(r.stdout or 0) * 1024


class Reader:
    """The program bcm, each run with a time limit and a limit of memory."""
    def __init__(self, program, limit, memory=MAX_MEMORY):
        self.program, self.limit, self.memory, self.asked = program, limit, memory, 0
        self.peak = 0  # the most memory a run held, in bytes; not less than this program's own at its start

    def wait(self, p, shown, err):
        """Until @p has ended; one past a limit is left running, for the caller to kill."""
        started = looked = time.monotonic()
        held = 0
        while p.returncode is None and held <= self.memory:
            pid, status, usage = os.wait4(p.pid, os.WNOHANG)
            now = time.monotonic()
            if pid:
                p.returncode = os.waitstatus_to_exitcode(status)
                held = usage.ru_maxrss * (1 if SYSTEM == "macos" else 1024)
                self.peak = max(self.peak, held)
            elif now - started > self.limit:
                where = stacks(p.pid)
                raise Hang("%s: no end within %d s: %s%s" % (shown, self.limit, tail(said(err)), where))
            elif now - looked > 1:
                held, looked = resident(p.pid), now
            else:
                time.sleep(0.01)
        if held > self.memory:
            raise TooMuchMemory("%s: %d MiB of memory, the limit is %d: %s" % (
                shown, held >> 20, self.memory >> 20, tail(said(err))))

    def ask(self, args, secret=b"", keep=True):
        """@secret on stdin, always a pipe: at a terminal bcm would wait for a passphrase. The output goes through a
        file, so that a wrong one of any length does no harm; without @keep only its size and hash are taken."""
        self.asked += 1
        shown = " ".join(os.fsdecode(a) for a in args)
        with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
            p = subprocess.Popen([self.program, *args], stdin=subprocess.PIPE, stdout=out, stderr=err,
                                 start_new_session=True, preexec_fn=limit_files)
            try:
                with contextlib.suppress(BrokenPipeError):  # it need not read it
                    with p.stdin:
                        p.stdin.write(secret)
                self.wait(p, shown, err)
            finally:
                if p.poll() is None:
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait()
            if p.returncode not in CLEAN:
                raise Crash("%s: exit code %d: %s" % (shown, p.returncode, tail(said(err))))
            size = out.seek(0, os.SEEK_END)
            out.seek(0)
            digest = sha256(out)
            out.seek(0)
            return Answer(p.returncode, out.read() if keep else None, said(err), size, digest)


class Report:
    """The failures, by kind; and which of the @expected differences occurred."""
    KINDS = ("wrong answer", "crash", "hang", "memory", "image changed", "expectation", "bundle")

    def __init__(self, expected):
        self.expected = expected  # (row, command, difference) -> reason
        self.met, self.asked, self.failures = set(), set(), []

    def fail(self, kind, row, command, text):
        self.failures.append((kind, "%s: %s: %s" % (row, command, text)))

    def differs(self, row, command, difference, detail=""):
        """@difference is a wrong answer, unless it is expected."""
        if (row, command, difference) in self.expected:
            self.met.add((row, command, difference))
        else:
            self.fail("wrong answer", row, command, difference + detail)

    def complete(self, row, command):
        """All of @command was asked of @row, so what is expected of it has occurred, or it never will."""
        self.asked.add((row, command))

    def end(self):
        """The counts and the failures, printed; the exit code."""
        for key in sorted(set(self.expected) - self.met):
            if key[:2] in self.asked:
                self.fail("expectation", key[0], key[1], "did not occur, so correct or remove its line in expected.tsv: " + key[2])
        for kind, text in self.failures[:MAX_SHOWN]:
            print("FAIL: %s: %s" % (kind, text))
        if len(self.failures) > MAX_SHOWN:
            print("FAIL: and %d more" % (len(self.failures) - MAX_SHOWN))
        if os.environ.get("GITHUB_ACTIONS"):  # a job's log needs a login, its annotations do not
            for kind, text in self.failures[:10]:
                line = " ".join(("%s: %s" % (kind, text))[:900].split())
                print("::error::" + line.encode("ascii", "backslashreplace").decode().replace("%", "%25"))
        kinds = collections.Counter(kind for kind, _ in self.failures)
        print("failures: " + ", ".join("%s %d" % (k, kinds[k]) for k in self.KINDS))
        return 1 if self.failures else 0


def volume(directory):
    """How the volume of @directory treats names and links otherwise than Linux's do: a line for each."""
    found = []

    def make(what, name, target=None):
        """The names in a new directory after @name was made there: a file, or a link to @target."""
        with tempfile.TemporaryDirectory(dir=directory) as d:
            path = os.path.join(os.fsencode(d), name)
            try:
                if target:
                    os.symlink(target, path)
                else:
                    open(path, "wb").close()
            except OSError as e:
                found.append("%s: refused with %s" % (what, errno.errorcode.get(e.errno, e.errno)))
                return
            there = os.listdir(os.fsencode(d))
            if there != [name]:
                found.append("%s: comes back as %s" % (what, " ".join(map(esc, there))))

    def one_name(what, first, second):
        with tempfile.TemporaryDirectory(dir=directory) as d:
            open(os.path.join(os.fsencode(d), first), "wb").close()
            if os.path.lexists(os.path.join(os.fsencode(d), second)):
                found.append("%s: one name" % what)

    make("a name that is not UTF-8", b"not\xfftext")
    make("a composed name", COMPOSED)
    make("a decomposed name", DECOMPOSED)
    make("a link target of 4095 bytes", b"link", b"d" * 4095)
    one_name("README and Readme", b"README", b"Readme")
    one_name("composed and decomposed", COMPOSED, DECOMPOSED)
    return found


def check_volume(directory, report):
    """That the volume behaves as expected.tsv takes for granted; what it does is shown in any case."""
    found = volume(directory)
    for line in found or ["as Linux's do"]:
        print("the volume exported to: %s" % line)
        if os.environ.get("GITHUB_ACTIONS"):
            print("::notice::the volume exported to: %s" % line)
    for line in found:
        report.differs("*", "volume", line)
    report.complete("*", "volume")


def read_expected(path, system):
    """(row, command, difference) -> reason, of the lines for any system and for @system."""
    out = {}
    with open(path, encoding="ascii") as f:
        for line in f:
            if line.startswith("#"):
                continue
            when, several, commands, difference, reason = line.rstrip("\n").split("\t")
            if when not in ("any", "macos") or not reason:
                raise ValueError("%s: not a line of it: %r" % (path, line))
            if when in ("any", system):
                out.update({(row, command, difference): reason for row in several.split(",")
                            for command in commands.split(",")})
    return out


def sha256(f):
    h = hashlib.sha256()
    for block in iter(lambda: f.read(BLOCK), b""):
        h.update(block)
    return h.hexdigest()


def file_sha(path):
    with open(path, "rb") as f:
        return sha256(f)


class Bundle:
    """What `bti pack` wrote to @path, and the answers recorded there."""
    def __init__(self, path, recording):
        self.path, self.answers = path, {}
        self.rows = self.load("index.json").get("rows")
        if not self.rows:
            raise BadBundle("index.json names no rows")
        if not recording:
            recorded = self.load(ANSWERS)
            if recorded.get("schema") != SCHEMA:
                raise BadBundle("%s: schema %r, not %d" % (ANSWERS, recorded.get("schema"), SCHEMA))
            self.answers = recorded["rows"]

    def load(self, name):
        try:
            with open(os.path.join(self.path, name), encoding="utf-8") as f:
                return json.load(f)
        except (OSError, ValueError) as e:
            raise BadBundle("%s: %s" % (name, e)) from e

    def read(self, name):
        with open(os.path.join(self.path, name), "rb") as f:
            return f.read()

    def truth(self, row):
        """The manifest of @row, or of the row it is made from: the one committed in bcachefs-test-images."""
        entry = self.rows[self.rows[row]["base"] or row]
        text, committed = self.read(entry["manifest"]), os.path.join(GENERATOR, "manifests", entry["tree"])
        want = {".tsv": text, ".sha256": manifest.sha256_line(text)}
        if not any(os.path.exists(committed + e) and self.read(committed + e) == what for e, what in want.items()):
            raise BadBundle("%s is not the manifest of %s in bcachefs-test-images" % (entry["manifest"], entry["tree"]))
        return manifest.read_manifest(os.path.join(self.path, entry["manifest"]))

    def unpack(self, row, directory):
        """The image files of @row, unpacked into @directory."""
        out = []
        for image in self.rows[row]["images"]:
            path = os.path.join(directory, image["name"])
            try:
                with gzip.open(os.path.join(self.path, image["file"])) as src, open(path, "wb") as dst:
                    shutil.copyfileobj(src, dst, BLOCK)
            except (EOFError, zlib.error, gzip.BadGzipFile) as e:
                raise BadBundle("%s: %s" % (image["file"], e)) from e
            if file_sha(path) != image["sha256"]:
                raise BadBundle("%s is not the image that index.json describes" % image["file"])
            out.append(path)
        return out

    def secret(self, row):
        name = self.rows[row]["passphrase"]
        return self.read(name) if name else b""


# What bcm says, as manifests

def listed(text):
    """The output of `list -R` as a manifest without sha256."""
    out = {}
    for line in text.decode("utf-8").split("\n")[:-1]:
        kind, perm, size, mtime, path = line.split(" ", 4)
        target = None
        if kind == "l":
            path, target = path.rsplit(" -> ", 1)
        out[unesc(path)] = {"kind": kind, "perm": int(perm, 8), "size": int(size) if kind in "fl" else 0,
                            "mtime": mtime, "sha256": "-", "target": target and unesc(target)}
    return out


def without_lost_found(entries):
    return {p: e for p, e in entries.items() if p.split(b"/")[0] != LOST_FOUND}


def copied(entries):
    """@entries as an export gives them: no setuid, setgid or sticky bit; a link's own mode is the host's."""
    return {p: dict(e, perm=0o777 if e["kind"] == "l" else e["perm"] & 0o777) for p, e in entries.items()}


def exported(directory):
    """What an export wrote to @directory, as a manifest, and the text of its list of what is missing."""
    entries, lists = without_lost_found(manifest.manifest(directory)), b""
    for path in [p for p in entries if SKIPPED.fullmatch(p)]:
        with open(os.path.join(os.fsencode(directory), path), "rb") as f:
            lists += f.read()
        del entries[path]
    for e in entries.values():
        if e["kind"] == "l":  # the host's own: 0777 on Linux, 0777 less the umask on a Mac
            e["perm"] = 0o777
    return entries, lists


def plain(text):
    """@text of bcm's without its escapes."""
    return re.sub(rb"\\x([0-9a-f]{2})|\\\\", lambda m: bytes([int(m[1], 16)]) if m[1] else b"\\", text)


def seen(directory):
    """The tree at @directory as a manifest, without what gives an error, and those: path -> the error's name. Third,
    of those that can be looked at but not read: path -> what is seen."""
    top, entries, errors, unread = os.fsencode(directory), {}, {}, {}

    def failed(path, e):
        errors[os.path.relpath(path, top)] = errno.errorcode.get(e.errno, str(e.errno))

    for at, folders, files in os.walk(top, onerror=lambda e: failed(e.filename, e)):
        for path in (os.path.join(at, name) for name in folders + files):
            entry = None
            try:
                st = os.lstat(path)
                kind = manifest.kind_of(st.st_mode)
                entry = {"kind": kind, "perm": st.st_mode & 0o7777, "size": st.st_size if kind in "fl" else 0,
                         "mtime": "%d.%09d" % divmod(st.st_mtime_ns, 10**9)}
                entries[os.path.relpath(path, top)] = dict(
                    entry, sha256=file_sha(path) if kind == "f" else "-", target=os.readlink(path) if kind == "l" else None)
            except OSError as e:
                failed(path, e)
                if entry:
                    unread[os.path.relpath(path, top)] = entry
    return entries, errors, unread


def whose(same, own):
    """Of the files @same, which have equal data, the one that was saved: @own if it is one of them."""
    return own if own in same else same[0] if same else None


def names(text, path):
    """Whether bcm's message @text names @path, escaped as in a listing or not."""
    return b"/" + path in plain(text)


def named(text):
    """{(what is said, path)} of the lines of an export's @text that name something."""
    return {("folder not verified" if FOLDER_ONLY in why else what.decode(), path) for what, path, why in NAMED.findall(text)}


def below(path, top):
    return path.startswith(top + b"/")


def spread(items, most):
    """@most of @items, evenly spread; all of them if there are no more."""
    n = min(most, len(items))
    return [items[i * len(items) // n] for i in range(n)]


def subvolumes(ops):
    """The output of `bcm subvolumes` after the generator's @ops: IDs are given in the order of creation. A deleted one
    keeps its line, here without a path; what was made from it counts as made from what that was made from."""
    every = [{"path": "/", "flags": [], "from": 0, "in": 0}]
    live = {"/": 1}  # path -> ID
    for op in ops.decode("ascii").splitlines():
        word = op.split(" ")
        if word[0] in ("subvol", "snapshot"):
            ro = ["ro"] if word[-1] == "ro" else []
            path = word[-2] if ro else word[-1]
            holder = max((p for p in live if path.startswith(p.rstrip("/") + "/")), key=len)
            snap = word[0] == "snapshot"
            every.append({"path": path, "flags": ro + ["snapshot"] * snap, "from": live[word[1]] if snap else 0,
                         "in": live[holder]})
            live[path] = len(every)
        elif word[0] == "rename":
            for path in [p for p in live if p == word[1] or p.startswith(word[1] + "/")]:
                new = word[2] + path[len(word[1]):]
                live[new] = live.pop(path)
                every[live[new] - 1]["path"] = new
        elif word[0] == "delete-subvol":
            gone = live.pop(word[1])
            for s in every:
                if s["from"] == gone and "deleted" not in s["flags"]:
                    s["from"] = every[gone - 1]["from"]
            every[gone - 1].update(path=None, flags=every[gone - 1]["flags"] + ["deleted"])
            every[gone - 1]["in"] = 0
    return "".join("%d %s %d %d%s\n" % (n, ",".join(s["flags"]) or "-", s["from"], s["in"],
                                        "" if s["path"] is None else " " + s["path"])
                   for n, s in enumerate(every, 1)).encode("ascii")


def unverified(path):
    """The name that export --rescue gives a good file @path that cannot be verified."""
    head, slash, name = path.rpartition(b"/")
    stem, dot, ending = name.rpartition(b".")
    if not stem.strip(b".") or not ending:
        stem, dot, ending = name, b"", b""
    return head + slash + stem + b".unverified" + dot + ending


class Row:
    """The checks of one row; its images are in @directory. @export: whether export is checked too. @upstream:
    upstream's program, when recording."""
    def __init__(self, bundle, name, directory, reader, report, export, upstream=None):
        self.bundle, self.name, self.directory = bundle, name, directory
        self.reader, self.report, self.upstream = reader, report, upstream
        self.entry, self.secret = bundle.rows[name], bundle.secret(name)
        self.flags = self.entry["flags"]
        self.images = bundle.unpack(name, directory)
        self.answers = bundle.answers.setdefault(name, {})
        self.exports = export
        self.hashes = [image["sha256"] for image in self.entry["images"]]
        self.in_node = self.same_node()
        self.exported = None  # what an export gave: the numbers of files and links, and of folders that may lack something
        self.listing = None  # what `list -R` gave, for the parts after it

    def same_node(self):
        """The paths whose inodes are in the damaged node."""
        if self.name != IN_NODE:
            return set()
        lines = self.bundle.read(self.entry["damaged"]).splitlines()
        return {unesc(line.split(b"\t")[0].decode("ascii")) for line in lines if not line.startswith(b"#")}

    @property
    def damaged(self):
        return self.name in DAMAGED or self.name in PLANNED

    def older(self, answer):
        """Whether @answer is of an older state, and says so: a writer that was killed can leave a journal without one of its
        newest entries. The exit code has to be READ then."""
        return "unclean" in self.flags and OLDER_STATE in answer.err

    @property
    def shut_down(self):
        """Whether the last writer shut the filesystem down. The flags in index.json do not say it of a row whose fixture was
        killed; and the superblock of a refused row may say anything."""
        return "unclean" not in self.flags and self.name not in rows.CRASHED and self.name not in REFUSED

    def ask(self, *args, images=None, secret=None, keep=True):
        """bcm's answer. After every run, also a crashed one, each image file must have the hash it had before."""
        image = ":".join(images or self.images)
        try:
            a = self.reader.ask([image if a == IMAGE else a for a in args], self.secret if secret is None else secret, keep)
            for words in (UNSAFE, OLDER_STATE):
                if self.shut_down and words in a.err:
                    self.differs(args[0], "it was shut down, but bcm says: %s" % words.decode())
            return a
        finally:
            after = [file_sha(path) for path in self.images]
            for path, old, new in zip(self.images, self.hashes, after):
                if new != old:
                    self.report.fail("image changed", self.name, args[0], os.path.basename(path))
            self.hashes = after

    def linux(self, question, answer):
        """The answer recorded on Linux; when recording, that is this @answer."""
        if self.upstream:
            self.answers[question] = answer
        if question not in self.answers:
            raise BadBundle("no recorded answer to: %s; make the bundle again with this bcm" % question)
        return self.answers[question]

    def differs(self, command, difference, detail=""):
        self.report.differs(self.name, command, difference, detail)

    def code(self, command, answer, want):
        """Whether @answer has the exit code @want."""
        if answer.code != want:
            self.differs(command, "exit %d" % answer.code, " instead of %d: %s" % (want, tail(answer.err)))
        return answer.code == want

    def same(self, command, truth, got, fields):
        for line in manifest.diff(truth, got, fields, ("image", "bcm")):
            self.differs(command, line)

    def run(self):
        """Every check that fits the row."""
        if self.name in REFUSED:
            parts = [("refusal", self.refusal)] + ([("export", self.refused_export)] if self.exports else [])
        else:
            self.truth = self.bundle.truth(self.name)
            if self.damaged or any(f.startswith("fixture=") for f in self.flags):
                # changed after format, which touched directories: only Linux knows their times
                self.truth = {p: dict(e, mtime=manifest.UNKNOWN) if e["kind"] == "d" else e
                              for p, e in self.truth.items()}
            parts = [("show-super", self.show_super), ("list", self.list), ("cat", self.cat)]
            if not self.damaged:
                parts.append(("subvolumes", self.subvolumes))
            if self.exports:
                parts.append(("export", self.export))
                if self.name in RESCUED:
                    parts.append(("rescue", self.rescue))
            if "locked" in self.flags:
                parts.append(("passphrase", self.locked))
            if len(self.images) > 1:
                parts.append(("one image", self.one_image))
        runs = {}
        for command, check in parts:
            before, runs[command] = self.reader.asked, None
            try:
                check()
                self.report.complete(self.name, command)
                runs[command] = self.reader.asked - before
            except Crash as e:
                self.report.fail(e.kind, self.name, command, str(e))
            except Hang as e:
                self.report.fail("hang", self.name, command, "%s; the rest of this row was not asked" % e)
                raise
        self.nothing_left_out(runs)

    def nothing_left_out(self, runs):
        """That each command of the record was run as often as there: @runs, None for one that crashed."""
        want = self.linux("runs", runs)
        for command in sorted(set(want) | set(runs)):
            if command in ("export", "rescue") and not (self.exports and command in want):
                continue  # switched off, here or there
            if runs.get(command, 0) not in (None, want.get(command, 0)):
                self.differs("runs", "%s: %d runs of bcm, on Linux %d" % (command, runs.get(command, 0),
                                                                       want.get(command, 0)))

    def show_super(self):
        """The text of upstream's program for each image file, but for its last part, which describes the host's
        disk and which bcm leaves out."""
        text = None
        if self.upstream:
            text = ""
            for image in self.images:
                r = subprocess.run([self.upstream, "show-super", image], input=self.secret, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE)
                own = re.split(r"^Device \d+:", r.stdout.decode(), maxsplit=1, flags=re.M)[0]
                if len(own.splitlines()) < MIN_SUPER_LINES:
                    raise BadBundle("upstream's show-super: exit code %d: %s" % (r.returncode, tail(r.stderr)))
                text += own
        a = self.ask("show-super", IMAGE)
        want = self.linux("show-super", text)
        if self.code("show-super", a, OK) and a.out != want.encode():
            self.differs("show-super", "not upstream's text", first_difference(want.encode(), a.out))

    def list(self):
        a = self.ask("list", "-R", IMAGE)
        text = a.out
        if "empty" in self.flags:  # an old, empty filesystem gets its lost+found in memory, at each open
            text = re.sub(rb"^(d \d+ \d+ )\S+( lost\+found)$", rb"\1-\2", text, flags=re.M)
        if not self.code("list", a, READ if self.damaged or self.older(a) else OK):
            return
        if self.older(a):
            print("%s: bcm reads an older state, and says so: %s" % (self.name, tail(a.err)))
        want = self.linux("list", text.decode("latin-1")).encode("latin-1")
        if text != want:
            self.differs("list", "not the text from Linux", first_difference(want, text))
        try:
            self.listing = without_lost_found(listed(text))
        except ValueError as e:
            return self.differs("list", "not a listing", ": %s" % e)
        got = self.listing
        if "unclean" in self.flags:  # the kill left a part of the tree, and perhaps of a file
            strange = {p: e for p, e in got.items() if p not in self.truth}
            self.same("list", {}, strange, ())
            self.same("list", {p: self.truth[p] for p in got if p in self.truth},
                      {p: e for p, e in got.items() if p in self.truth}, ("kind", "perm"))
            if not got:
                self.differs("list", "nothing listed")
            return
        self.same("list", *self.readable(got), LISTED)
        if self.name in PLANNED:
            for path in sorted(set(NOT_READ.findall(a.err))):
                self.differs("list", "not read: " + path.decode())
        self.unverified_entries(a.err)
        self.said("list", a.err)

    def unverified_entries(self, err):
        """That a listing names what has its inode in the damaged node, all of it or as many as it names, and nothing else."""
        got = {path for what, path in named(err) if what == "not verified"}
        for path in sorted(got - self.in_node):
            self.differs("list", "not verified: " + path.decode("utf-8", "replace"))
        want = min(len(self.in_node), MAX_NAMED)
        if len(got & self.in_node) != want:
            self.differs("list", "%d entries in the damaged node are named, not %d" % (len(got & self.in_node), want))

    def readable(self, got):
        """What the row must give, and @got, without what may be there or not: in a damaged row the unreadable
        directory itself and, where it is right, what is below it."""
        if self.name not in DAMAGED:
            return self.truth, got
        bad = DAMAGED[self.name]
        truth = {p: e for p, e in self.truth.items() if not below(p, bad) or p in got}
        return truth, {p: e for p, e in got.items() if p != bad or p in truth}

    def said(self, command, err):
        """That bcm says what it must about the row."""
        if self.name in DAMAGED and not names(err, DAMAGED[self.name]):
            self.differs(command, "the damaged /%s is not named" % esc(DAMAGED[self.name]))
        if self.name == IN_NODE and b"inodes" not in err:
            self.differs(command, "the damaged btree is not named")
        if self.name in ACCEPTED and ACCEPTED[self.name] not in err:
            self.differs(command, "says nothing of: %s" % ACCEPTED[self.name].decode())

    def cat(self):
        files = {p: e["sha256"] for p, e in self.truth.items() if e["kind"] == "f"}
        if "unclean" in self.flags:
            files = dict.fromkeys(p for p, e in (self.listing or {}).items() if e["kind"] == "f")
        if self.name in DAMAGED:
            files = {p: s for p, s in files.items() if not below(p, DAMAGED[self.name])}
            if self.ask("cat", IMAGE, esc(DAMAGED[self.name]), keep=False).code == OK:
                self.differs("cat", "exit 0 for the damaged entry")
        most = LOCKED_CATS if self.secret else min(CATS, PLANNED_CATS) if self.name in RESCUED else CATS
        if self.name in PLANNED:
            self.planned_cats(files)
            files = {}
        for path in spread(sorted(files), most):
            self.cat_one(path, files[path])
            if "--casefold" in (self.entry["format_args"] or ()):  # found by its name in any case
                name = path.decode()
                for other in {name.upper(), name.lower()} - {name}:
                    self.cat_one(other.encode(), files[path])
        a = self.ask("cat", IMAGE, "/no such/file", keep=False)
        # with the damaged node met on the way nobody can tell, as in planned_cats()
        want = READ if self.name == IN_NODE and a.code == READ or self.older(a) else NOT_FOUND
        if self.code("cat", a, want) and a.size:
            self.differs("cat", "output for a file that is not there")

    def planned_cats(self, files):
        """The @files of a PLANNED row: each with a line in expected.tsv, and some of the others. One in the damaged
        node is given, with the exit code READ; for the others there the engine may have met the node, or not."""
        lines = [d for row, command, d in self.report.expected if (row, command) == (self.name, "cat")]
        planned = {unesc(d.rsplit(": exit ", 1)[0]) for d in lines}
        others = sorted(set(files) - planned - self.in_node)
        asked = planned | set(spread(others, PLANNED_CATS)) | set(spread(sorted(self.in_node & set(files)), PLANNED_CATS))
        for path in sorted(asked):
            a = self.ask("cat", IMAGE, esc(path), keep=False)
            right = a.sha256 == files.get(path)
            codes = (READ,) if path in self.in_node else (OK, READ) if self.name == IN_NODE else (OK,)
            if not right or a.code not in codes:
                what = "right content" if right else "other content " + a.sha256[:16] if a.size else "no output"
                self.differs("cat", "%s: exit %d, %s" % (esc(path), a.code, what), ": " + tail(a.err))

    def cat_one(self, path, want):
        a = self.ask("cat", IMAGE, esc(path), keep=False)
        want = want or self.linux("cat " + esc(path), a.sha256)
        if a.code != (READ if self.older(a) else OK) or a.sha256 != want:
            self.differs("cat", "%s: other content" % esc(path), ": exit code %d, %d bytes: %s" % (
                a.code, a.size, tail(a.err)))

    def subvolumes(self):
        a = self.ask("subvolumes", IMAGE)
        want = subvolumes(self.bundle.read(self.entry["ops"]) if self.entry["ops"] else b"")
        got = DELETED.sub(rb"\1", a.out)
        if self.code("subvolumes", a, READ if self.older(a) else OK) and got != want:
            self.differs("subvolumes", "not those that were made", first_difference(want, got))

    def export(self):
        """What an export wrote, against the manifest (docs/test-images.md); only with --export."""
        if self.listing is None:
            return self.differs("export", "not checked, as there is no listing to compare it with")
        out = os.path.join(self.directory, "export")
        a = self.ask("export", IMAGE, out)
        self.code("export", a, READ if self.damaged or self.older(a) else OK)
        try:
            got, lists = exported(out)
        finally:
            shutil.rmtree(out, ignore_errors=True)
        if "unclean" in self.flags:  # the entries as listed, the data as on Linux
            data = self.linux("export", {esc(p): e["sha256"] for p, e in got.items()})
            truth = {p: dict(e, sha256=data.get(esc(p), "none on Linux")) for p, e in self.listing.items()}
        else:
            truth, got = self.readable(got)
            truth = {p: dict(e, mtime=self.listing[p]["mtime"]) if p in self.listing else e for p, e in truth.items()}
        for path in sorted(p for p in self.in_node if truth[p]["kind"] != "d"):  # left out, as nobody can verify them
            del truth[path]
            if not names(a.err + lists, path):
                self.differs("export", "missing without a word: " + esc(path))
        truth = copied(truth)
        for path in sorted(p for p in truth if p not in got):
            if os.path.dirname(path) in truth and os.path.dirname(path) not in got:
                continue  # its directory is missing, and said to be
            self.differs("export", "missing " + esc(path))
            if truth[path]["kind"] not in SPECIAL and not names(a.err + lists, path):
                self.differs("export", "missing without a word: " + esc(path))
        there = {p: e for p, e in truth.items() if p in got}
        self.same("export", there, got, manifest.FIELDS)
        special = sum(e["kind"] in SPECIAL for e in truth.values())
        counted = sum(int(n) for n in SPECIAL_COUNT.findall(a.err))
        if counted != special:
            self.differs("export", "%d special files counted, not %d" % (counted, special))
        kinds = collections.Counter(e["kind"] for e in got.values())
        counts = {"files copied": kinds["f"], "links copied": kinds["l"]}
        if self.name in RESCUED:
            says = self.named("export", a.err, lists)
            folders = sum(what == "not read" and got.get(p, {}).get("kind") == "d" for what, p in says)
            self.exported = kinds["f"] + kinds["l"], folders
            counts.update(self.lost(says, folders, []))
        elif "unclean" not in self.flags and any(what == "note" for what, _ in named(a.err)):
            self.differs("export", "a note about a good file", ": " + tail(a.err))
        self.counted("export", a.err, counts)
        self.said("export", a.err + lists)

    def named(self, command, err, lists):
        """What an export of one of RESCUED names, on stderr and in its list: the same in both, and exactly what is
        expected. In a damaged node that is all in it, the folders with the remark on their mode and time."""
        said, in_list = named(err), named(lists)
        both = said | in_list
        many = {what for what, n in collections.Counter(what for what, _ in both).items() if n > MAX_NAMED}
        silent = {(what, p) for what, p in both - said if what not in many}
        for where, lacking in (("on stderr", silent), ("in the list", both - in_list if self.damaged else ())):
            for what, path in sorted(lacking):
                self.differs(command, "%s: %s: not %s" % (what, esc(path), where))
        want = {("folder not verified" if self.truth[p]["kind"] == "d" else "not verified", p) for p in self.in_node}
        if command == "export":
            want |= {("not supported", p) for p, e in self.truth.items() if e["kind"] in SPECIAL}
        for what, path in sorted(want - both):
            self.differs(command, "does not name as %s: %s" % (what, esc(path)))
        for what, path in sorted(both - want):
            self.differs(command, "%s: %s" % (what, path.decode("utf-8", "replace")))
        return both

    @staticmethod
    def lost(says, folders, saved):
        """The numbers that go with what an export @says, @folders of which may hold more, and the names it @saved."""
        kinds = collections.Counter(what for what, _ in says)
        incomplete = sum(p.endswith(b".incomplete") for p in saved)
        unchecked = len(saved) - incomplete
        return {"damaged files skipped": kinds["not read"] - folders - incomplete, "damaged files saved": incomplete,
                "unverified files skipped": kinds["not verified"] - unchecked, "unverified files saved": unchecked,
                "folders that may hold more": folders, "folders not verified": kinds["folder not verified"]}

    def counted(self, command, err, counts):
        """That the last words give these @counts."""
        for what, n in counts.items():
            said = sum(int(k) for k in re.findall(COUNTS[what], err))
            if said != n:
                self.differs(command, "%s: %d in the last words, not %d" % (what, said, n))

    def rescue(self):
        """What export --rescue saved into an empty folder: only what is not known to be good, each file under a name
        that says so, and named. A line for each, with the file of the undamaged tree that has the same data."""
        out = os.path.join(self.directory, "rescue")
        a = self.ask("export", "--rescue", IMAGE, out)
        self.code("rescue", a, READ if self.damaged else OK)
        try:
            got, lists = exported(out) if os.path.exists(out) else ({}, b"")
        finally:
            shutil.rmtree(out, ignore_errors=True)
        data = {}
        for path, e in sorted(self.truth.items()):
            if e["kind"] in "fl":
                data.setdefault((e["kind"], e["sha256"], e["target"]), []).append(path)
        planned = {unverified(p): p for p in self.in_node if self.truth[p]["kind"] != "d"}
        saved = {p: e for p, e in got.items() if e["kind"] != "d"}
        for path in sorted(set(planned) - set(saved)):
            self.differs("rescue", "not saved: " + esc(planned[path]))
        for path, e in sorted(saved.items()):
            of = whose(data.get((e["kind"], e["sha256"], e["target"]), []), planned.get(path))
            if of is None or planned.get(path) != of:
                self.differs("rescue", "%s: %s" % (esc(path), "other data" if of is None else "the data of " + esc(of)))
            text = a.err + lists
            if path.rpartition(b"/")[2] not in text or path in planned and not names(text, planned[path]):
                self.differs("rescue", "saved without a word: " + esc(path))
        for path in sorted(p for p, e in got.items() if e["kind"] == "d" and not any(below(q, p) for q in saved)):
            self.differs("rescue", "an empty folder: " + esc(path))
        self.said("rescue", a.err + lists)
        says = self.named("rescue", a.err, lists)
        if self.exported:
            good, folders = self.exported
            self.counted("rescue", a.err, dict(self.lost(says, folders, list(saved)), **{
                "files copied": 0, "links copied": 0, "good files left out": good}))

    def locked(self):
        """Without the passphrase, or with a wrong one, nothing opens; no message holds the right one."""
        for what, secret in (("no", b""), ("a wrong", b"not " + self.secret)):
            a = self.ask("list", IMAGE, secret=secret)
            if a.code != OPEN or a.out:
                self.differs("passphrase", "%s passphrase: exit %d" % (what, a.code), ": " + tail(a.err))
            if self.secret.strip() in a.out + (a.err if not secret else b""):
                self.differs("passphrase", "%s passphrase: it was printed" % what)

    def one_image(self):
        """Of several image files, one alone is not taken for the whole."""
        for image in self.images:
            a = self.ask("list", "-R", IMAGE, images=[image])
            want = self.linux("list -R " + os.path.basename(image), a.code)
            if a.code == OK or a.code != want:
                self.differs("one image", "%s alone: exit %d" % (os.path.basename(image), a.code), ", on Linux %d" % want)

    def refusal(self):
        for args in (["list", "-R", IMAGE], ["subvolumes", IMAGE], ["cat", IMAGE, "files/size-1.bin"]):
            self.refused(*args)
        a = self.ask("show-super", IMAGE)
        got = [a.code, a.out.decode("latin-1")]
        if got != self.linux("show-super", got):
            self.differs("refusal", "show-super: not as on Linux: exit %d" % a.code)

    def refused(self, *args):
        code, message = REFUSED[self.name]
        a = self.ask(*args)
        if a.code != code or message not in a.err or a.out:
            self.differs("refusal", "%s: exit %d" % (args[0], a.code),
                         ", want %d and %r: %s" % (code, message.decode(), tail(a.err)))

    def refused_export(self):
        out = os.path.join(self.directory, "export")
        self.refused("export", IMAGE, out)
        if os.path.exists(out) and exported(out)[0]:
            self.differs("refusal", "export wrote files")


def first_difference(want, got):
    """The first line of @got that is not @want's."""
    want, got = want.splitlines(), got.splitlines()
    n = next((i for i, (w, g) in enumerate(zip(want, got)) if w != g), min(len(want), len(got)))
    line = lambda lines: ascii(lines[n].decode(errors="replace")) if n < len(lines) else "the end"
    return ": line %d is %s, not %s" % (n + 1, line(got), line(want))


def check(options, upstream=None):
    """Every row of the bundle; with @upstream, upstream's program, the answers are recorded in it."""
    with tempfile.TemporaryDirectory(prefix="images.") as work:
        report = Report(read_expected(os.path.join(HERE, "expected.tsv"), SYSTEM))
        bundle = Bundle(options.bundle, upstream is not None)
        only = getattr(options, "row", [])
        unknown = set(only) - set(bundle.rows)
        if unknown:
            raise BadBundle("no such row: %s" % ", ".join(sorted(unknown)))
        chosen = [r for r in bundle.rows if not only or r in only]
        if options.export:
            check_volume(work, report)
        reader = Reader(os.path.abspath(options.bcm), options.limit)
        print("%s: %s" % (options.command, reader.ask(["version"]).out.decode().strip()), flush=True)
        hung = 0
        for name in chosen:
            asked, failed = reader.asked, len(report.failures)
            if hung == MAX_HANGS:
                report.fail("hang", name, "row", "not asked: %d rows hung before it" % hung)
                continue
            directory = os.path.join(work, name)
            os.mkdir(directory)
            try:
                Row(bundle, name, directory, reader, report, options.export, upstream).run()
            except (BadBundle, KeyError) as e:
                report.fail("bundle", name, "row", "%s: %s" % (type(e).__name__, e))
            except OSError as e:
                report.fail("wrong answer", name, "row", "%s: %s" % (type(e).__name__, e))
            except Hang:
                hung += 1  # Row.run has reported it
            shutil.rmtree(directory, ignore_errors=True)
            print("%-20s %s  %d runs of bcm" % (name, "ok  " if len(report.failures) == failed else "FAIL",
                                                reader.asked - asked), flush=True)
        code = report.end()
        if code == 0 and upstream:
            with open(os.path.join(options.bundle, ANSWERS), "w", encoding="utf-8") as f:
                json.dump({"schema": SCHEMA, "rows": bundle.answers}, f, indent=1, sort_keys=True)
        print("%s: %s: %d rows, %d runs of bcm%s" % (
            options.command, "FAILED" if code else "ok", len(chosen), reader.asked,
            "" if options.export else "; EXPORT WAS NOT CHECKED: --export does"))
        return code


def bti(*args):
    """Runs the generator; it names each row that fails."""
    r = subprocess.run([sys.executable, "-I", BTI, *args], stdin=subprocess.DEVNULL)
    if r.returncode:
        raise BadBundle("bti %s: exit code %d" % (args[0], r.returncode))


def make_bundle(options):
    """The images built beside the bundle, packed into it, then checked, and the answers recorded."""
    if not os.path.realpath(options.bundle).startswith(os.path.realpath(OURS) + "/"):
        raise BadBundle("%s is not below %s, the only place this deletes in" % (options.bundle, OURS))
    if os.path.exists(options.bundle):
        raise BadBundle("%s is there already" % options.bundle)
    engines = ["--bcachefs-bin", options.bcachefs]
    for name, program in (("--fixture-bin", options.fixture_bin), ("--writer-bin", options.writer_bin)):
        engines += [name, program] if program else []
    wanted = [a for p in options.profile for a in ("--profile", p)] + [a for r in options.add_row for a in ("--row", r)]
    build = options.bundle + ".build"
    shutil.rmtree(build, ignore_errors=True)
    try:
        bti("build", "--out", build, *engines, *wanted)
        bti("pack", "--from", build, "--out", options.bundle)
    finally:
        shutil.rmtree(build, ignore_errors=True)
    return check(options, os.path.abspath(options.bcachefs))


def mounted(options):
    """The tree at options.directory against the listing on stdin, with the content that the manifest says."""
    truth = Bundle(options.bundle, True).truth(options.row)
    want, (got, errors, unread) = copied(listed(sys.stdin.buffer.read())), seen(options.directory)
    got, fields = copied(got), manifest.FIELDS
    if options.copy:  # cp and ditto treat modes, times and special files in their own ways
        fields = ("kind", "size", "sha256", "target")
        want, got = [{p: e for p, e in m.items() if e["kind"] not in SPECIAL} for m in (want, got)]
    unknown = 0
    for path, entry in want.items():
        entry["sha256"] = truth[path]["sha256"] if path in truth else "-"
        if entry["kind"] == "f" and entry["sha256"] == "-":
            unknown += 1
            if path in got:
                got[path]["sha256"] = "-"
    wrong = []
    due = {DAMAGED[options.row]: "EIO"} if options.row in DAMAGED else {}
    for path in due:
        if unread.get(path) != STAND_IN:
            wrong.append("%s: not a stand-in: %s" % (esc(path), unread.get(path, "it cannot be looked at, or can be read")))
    if options.row in NOT_MOUNTED and not options.copy:
        path, error = NOT_MOUNTED[options.row]
        due[path] = error
        if want.pop(path, None) is None:
            wrong.append("%s: bcm does not list it" % esc(path))
    wrong += manifest.diff(want, got, fields, ("bcm", "folder"))
    for path in sorted(set(errors) | set(due)):
        if errors.get(path) != due.get(path):
            wrong.append("%s: %s, not %s" % (esc(path), errors.get(path, "no error"), due.get(path, "readable")))
    for line in wrong[:MAX_SHOWN]:
        print("FAIL: %s: %s" % (options.row, line))
    print("%s: %d entries, %d differences, %d with an error as expected, %d files whose content no manifest has" % (
        options.row, len(got), len(wrong), len(due), unknown))
    return 1 if wrong else 0


def keep_out_of_tmp():
    """Temporary files go below our own folder (AGENTS.md rule 2.4), also without scripts/lib.sh."""
    if not os.environ.get("TMPDIR"):
        tempfile.tempdir = OURS + "/tmp"
        os.makedirs(tempfile.tempdir, exist_ok=True)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("bundle", help="on Linux: build, pack, check and record")
    make.add_argument("bundle", metavar="OUT", help="a folder that is not there yet")
    make.add_argument("bcm")
    make.add_argument("bcachefs", help="upstream's program")
    make.add_argument("--profile", action="append", required=True, help="of bcachefs-test-images (repeatable)")
    make.add_argument("--add-row", action="append", default=[], help="a row besides the profile's (repeatable)")
    make.add_argument("--fixture-bin", help="bc-fixture, for snapshots and damaged rows")
    make.add_argument("--writer-bin", help="for the lz4 and gzip rows")
    test = commands.add_parser("check-bundle", help="compare with the recorded answers")
    test.add_argument("bundle")
    test.add_argument("bcm")
    test.add_argument("--row", action="append", default=[], help="only this row (repeatable)")
    for command in (make, test):
        command.add_argument("--export", action="store_true", help="check export too")
        command.add_argument("--limit", type=int, default=120, help="seconds one run of bcm may take (default: 120)")
    for name, what in (("unpack", "the image of one row"), ("mounted", "a mounted row against `bcm list -R` on stdin")):
        command = commands.add_parser(name, help=what)
        for argument in ("bundle", "row", "directory"):
            command.add_argument(argument)
    command.add_argument("--copy", action="store_true", help="a copy: only kinds, sizes, content and links")
    options = parser.parse_args(argv)
    keep_out_of_tmp()
    try:
        if options.command == "unpack":
            print(":".join(Bundle(options.bundle, True).unpack(options.row, options.directory)))
            return 0
        if options.command == "mounted":
            return mounted(options)
        return make_bundle(options) if options.command == "bundle" else check(options)
    except (BadBundle, Crash, Hang) as e:
        print("FAIL: %s" % e)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
