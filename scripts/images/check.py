#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Checks bcm on the images of a bundle (docs/contracts/test-images.md).

  check.py check  BUNDLE BCM           every answer against the generator's manifests and the answers from Linux
  check.py damage BUNDLE BCM           copies of the readable images, cut short or with flipped bits
  check.py record BUNDLE BCM BCACHEFS  on Linux, for bundle.sh: check, and record the answers in the bundle

Exit codes: 0 all right, 1 a failure (each is named), 2 usage. Standard library only, Python 3.9 or newer, no root.
The manifests are read, and the damage is made, by the modules of bcachefs-test-images: scripts/images/fetch.sh.
"""

import argparse
import collections
import gzip
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import zlib

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
GENERATOR = "/var/tmp/macbcachefs/test-images"  # scripts/lib.sh: IMAGES_REPO
sys.path.insert(0, os.path.join(GENERATOR, "lib"))
try:
    from bti import hostile, manifest
    from bti.manifest import esc, unesc
except ImportError:
    sys.exit("check.py: no bcachefs-test-images in %s; run scripts/images/fetch.sh" % GENERATOR)

ANSWERS = "answers.json"
SCHEMA = 1
IMAGE = "{image}"  # stands for a row's image files in a command
LOST_FOUND = b"lost+found"  # the root's: format makes it, so no manifest has it
SKIPPED = re.compile(rb"bcm-skipped(-\d+)?\.txt")  # the list of what an export left out
LISTED = ("kind", "perm", "size", "mtime", "target")  # what a listing says of an entry
NO_EXPORT = b"not on macOS yet"  # in bcm's usage text while export has no writer for macOS

# bcm's exit codes (crates/bcm-core/src/error.rs); any other is a crash
OK, OPEN, NOT_FOUND, READ = 0, 4, 5, 6
CLEAN = (OK, 2, 3, OPEN, NOT_FOUND, READ, 7, 8)

# Rows that must be refused, or fail: the exit code of every command that opens the filesystem, and its message
REFUSED = {
    "future-incompat": (OPEN, b"incompatible version"),
    "future-major": (OPEN, b"Unsupported superblock version"),
    "unknown-incompat": (OPEN, b"incompatible feature bit 62"),
    "unknown-incompat-hi": (OPEN, b"incompatible feature bit 64"),
    "clean-bit-cleared": (READ, b"inode 1:4096"),
    "scrypt-huge": (OPEN, b"scrypt parameters"),
}
# Changed copies that are read like the row they are made from, and what bcm says about them
ACCEPTED = {"future-minor-ok": b"Version downgrade required"}
# Damaged rows, and what cannot be read there: all else is given, that is named, and the exit code is READ
DAMAGED = {"dangling-subvol": b"keep", "subvol-loop": b"vol/x/back", "drop-subvol": b"snaps",
           "damaged-dirent": b"mixed/ghost"}

CATS = 40  # files of a row read by cat, evenly spread: each opens the image again
LOCKED_CATS = 5  # of an encrypted row, where each open derives the key again
MIN_SUPER_LINES = 20  # a shorter show-super of upstream's is an error message
MAX_HANGS = 3  # rows; after that the rest is not asked: each would wait for the limit again
MAX_SHOWN = 60  # failures printed


class Crash(Exception):
    """bcm ended by a signal, or with an exit code that is none of its own."""


class Hang(Exception):
    """bcm did not end within the limit."""


class BadBundle(Exception):
    """The bundle is damaged, incomplete, or not of the pinned generator."""


Answer = collections.namedtuple("Answer", "code out err")


def tail(err, lines=6):
    return " | ".join(err.decode(errors="replace").splitlines()[-lines:])[-600:]


def stacks(pid):
    """The stacks of the hung process @pid, where macOS's sample(1) gives them."""
    if not shutil.which("sample"):
        return ""
    r = subprocess.run(["sample", str(pid), "2", "-mayDie"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return "\n" + r.stdout.decode(errors="replace")


class Reader:
    """The program bcm, each run with a time limit."""
    def __init__(self, program, limit):
        self.program, self.limit, self.asked = program, limit, 0

    def ask(self, args, secret=b""):
        """@secret on stdin, always a pipe: at a terminal bcm would wait for a passphrase."""
        self.asked += 1
        shown = " ".join(os.fsdecode(a) for a in args)
        p = subprocess.Popen([self.program, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, start_new_session=True)
        try:
            out, err = p.communicate(secret, self.limit)
        except subprocess.TimeoutExpired:
            where = stacks(p.pid)
            os.killpg(p.pid, signal.SIGKILL)
            _, err = p.communicate()
            raise Hang("%s: no end within %d s: %s%s" % (shown, self.limit, tail(err), where)) from None
        finally:
            if p.poll() is None:
                p.kill()
        if p.returncode not in CLEAN:
            raise Crash("%s: exit code %d: %s" % (shown, p.returncode, tail(err)))
        return Answer(p.returncode, out, err)


class Report:
    """The failures, by kind; and which of the @expected differences occurred."""
    KINDS = ("wrong answer", "crash", "hang", "image changed", "expectation", "bundle")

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
                self.fail("expectation", key[0], key[1], "no longer occurs, so remove it from expected.tsv: " + key[2])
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


def volume_kinds(directory):
    """The WHENs of expected.tsv that hold for the volume of @directory."""
    kinds = {"any"}
    with tempfile.TemporaryDirectory(dir=directory) as d:
        open(os.path.join(d, "case"), "wb").close()
        if os.path.exists(os.path.join(d, "CASE")):
            kinds.add("ignores-case")
        try:
            open(os.path.join(os.fsencode(d), b"\xff"), "wb").close()
        except OSError:
            kinds.add("refuses-bytes")
        try:
            os.symlink("d" * 4095, os.path.join(d, "link"))
        except OSError:
            kinds.add("short-links")
    return kinds


def read_expected(path, kinds):
    """(row, command, difference) -> reason, of the lines whose WHEN is one of @kinds."""
    out = {}
    with open(path, encoding="ascii") as f:
        for line in f:
            if line.startswith("#"):
                continue
            when, row, command, difference, reason = line.rstrip("\n").split("\t")
            unknown = set(when.split(",")) - {"any", "ignores-case", "refuses-bytes", "short-links"}
            if unknown or not reason:
                raise ValueError("%s: not a line of it: %r" % (path, line))
            if kinds & set(when.split(",")):
                out[row, command, difference] = reason
    return out


def file_sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


class Bundle:
    """What `bti pack` wrote to @path, and the answers recorded there."""
    def __init__(self, path, recording):
        self.path, self.answers = path, {}
        self.rows = self.load("index.json")["rows"]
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
        if not any(os.path.exists(committed + end) and self.read(committed + end) == what for end, what in want.items()):
            raise BadBundle("%s is not the manifest of %s in bcachefs-test-images" % (entry["manifest"], entry["tree"]))
        return manifest.read_manifest(os.path.join(self.path, entry["manifest"]))

    def unpack(self, row, directory):
        """The image files of @row, unpacked into @directory."""
        out = []
        for image in self.rows[row]["images"]:
            path = os.path.join(directory, image["name"])
            try:
                with gzip.open(os.path.join(self.path, image["file"])) as src, open(path, "wb") as dst:
                    shutil.copyfileobj(src, dst, 1 << 20)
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
    for line in text.decode("ascii").splitlines():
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
    return entries, lists


def names(said, path):
    """Whether bcm's message @said names @path, escaped as in a listing or not."""
    plain = re.sub(rb"\\x([0-9a-f]{2})|\\\\", lambda m: bytes([int(m[1], 16)]) if m[1] else b"\\", said)
    return b"/" + path in plain


def below(path, top):
    return path.startswith(top + b"/")


def spread(items, most):
    """At most @most of @items, evenly spread."""
    step = max(1, -(-len(items) // most))
    return items[::step]


def subvolumes(ops):
    """The output of `bcm subvolumes` after the generator's @ops: IDs are given in the order of creation."""
    ids, lines = {"/": 1}, ["1 - 0 0 /"]
    for op in ops.decode("ascii").splitlines():
        word = op.split(" ")
        if word[0] not in ("subvol", "snapshot"):
            continue
        path, made_from = word[-1 if word[-1] != "ro" else -2], ids[word[1]] if word[0] == "snapshot" else 0
        holder = max((p for p in ids if path.startswith(p.rstrip("/") + "/")), key=len)
        flags = "-" if not made_from else "ro,snapshot" if word[-1] == "ro" else "snapshot"
        lines.append("%d %s %d %d %s" % (len(ids) + 1, flags, made_from, ids[holder], path))
        ids[path] = len(ids) + 1
    return "".join(line + "\n" for line in lines).encode("ascii")


class Row:
    """The checks of one row; its images are in @directory. @upstream: upstream's program, when recording."""
    def __init__(self, bundle, name, directory, reader, report, upstream=None):
        self.bundle, self.name, self.directory = bundle, name, directory
        self.reader, self.report, self.upstream = reader, report, upstream
        self.entry, self.secret = bundle.rows[name], bundle.secret(name)
        self.flags = self.entry["flags"]
        self.images = bundle.unpack(name, directory)
        self.answers = bundle.answers.setdefault(name, {})
        self.exports = not reader.no_export

    def ask(self, *args, images=None, secret=None):
        image = ":".join(images or self.images)
        return self.reader.ask([image if a == IMAGE else a for a in args], self.secret if secret is None else secret)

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

    def same(self, command, truth, got, fields, who="image"):
        for line in manifest.diff(truth, got, fields, (who, "bcm")):
            self.differs(command, line)

    def run(self):
        """Every check, then whether the images are still the same."""
        if self.name in REFUSED:
            parts = [("refusal", self.refusal)]
        else:
            self.truth = self.bundle.truth(self.name)
            parts = [("show-super", self.show_super), ("list", self.list), ("cat", self.cat)]
            if self.name not in DAMAGED:
                parts.append(("subvolumes", self.subvolumes))
            if self.exports:
                parts.append(("export", self.export))
            if "locked" in self.flags:
                parts.append(("passphrase", self.locked))
            if len(self.images) > 1:
                parts.append(("one image", self.one_image))
        try:
            for command, check in parts:
                try:
                    check()
                    self.report.complete(self.name, command)
                except Crash as e:
                    self.report.fail("crash", self.name, command, str(e))
                except Hang as e:
                    self.report.fail("hang", self.name, command, "%s; the rest of this row was not asked" % e)
                    raise
        finally:
            for image, path in zip(self.entry["images"], self.images):
                if file_sha(path) != image["sha256"]:
                    self.report.fail("image changed", self.name, "sha256", image["name"])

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
        if not self.code("list", a, READ if self.name in DAMAGED else OK):
            return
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
        self.said("list", a.err)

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
        if self.name in ACCEPTED and ACCEPTED[self.name] not in err:
            self.differs(command, "says nothing of: %s" % ACCEPTED[self.name].decode())

    def cat(self):
        files = {p: e["sha256"] for p, e in self.truth.items() if e["kind"] == "f"}
        if "unclean" in self.flags:
            files = dict.fromkeys(p for p, e in self.listing.items() if e["kind"] == "f")
        if self.name in DAMAGED:
            files = {p: s for p, s in files.items() if not below(p, DAMAGED[self.name])}
            if self.ask("cat", IMAGE, esc(DAMAGED[self.name])).code == OK:
                self.differs("cat", "exit 0 for the damaged entry")
        for path in spread(sorted(files), LOCKED_CATS if self.secret else CATS):
            self.cat_one(path, files[path])
            if "--casefold" in (self.entry["format_args"] or ()):  # found by its name in any case
                name = path.decode()
                for other in {name.upper(), name.lower()} - {name}:
                    self.cat_one(other.encode(), files[path])
        a = self.ask("cat", IMAGE, "/no such/file")
        if self.code("cat", a, NOT_FOUND) and a.out:
            self.differs("cat", "output for a file that is not there")

    def cat_one(self, path, want):
        a = self.ask("cat", IMAGE, esc(path))
        got = hashlib.sha256(a.out).hexdigest()
        want = want or self.linux("cat " + esc(path), got)
        if a.code != OK or got != want:
            self.differs("cat", "%s: other content" % esc(path), ": exit code %d, %d bytes: %s" % (
                a.code, len(a.out), tail(a.err)))

    def subvolumes(self):
        a = self.ask("subvolumes", IMAGE)
        want = subvolumes(self.bundle.read(self.entry["ops"]) if self.entry["ops"] else b"")
        if self.code("subvolumes", a, OK) and a.out != want:
            self.differs("subvolumes", "not those that were made", first_difference(want, a.out))

    def export(self):
        out = os.path.join(self.directory, "export")
        a = self.ask("export", IMAGE, out)
        self.code("export", a, READ if self.name in DAMAGED else OK)
        got, lists = exported(out)
        if "unclean" in self.flags:  # the entries as listed, the data as on Linux
            data = self.linux("export", {esc(p): e["sha256"] for p, e in got.items()})
            truth = {p: dict(e, sha256=data.get(esc(p), "none on Linux")) for p, e in self.listing.items()}
        else:
            truth, got = self.readable(got)
        truth = copied(truth)
        for path in sorted(p for p in truth if p not in got):
            if os.path.dirname(path) in truth and os.path.dirname(path) not in got:
                continue  # its directory is missing, and said to be
            self.differs("export", "missing " + esc(path))
            if not names(a.err + lists, path):
                self.report.fail("wrong answer", self.name, "export", "missing without a word: " + esc(path))
        there = {p: e for p, e in truth.items() if p in got}
        self.same("export", there, got, manifest.FIELDS)
        self.said("export", a.err + lists)
        shutil.rmtree(out, ignore_errors=True)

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
        code, message = REFUSED[self.name]
        out = os.path.join(self.directory, "export")
        commands = [["list", "-R", IMAGE], ["subvolumes", IMAGE], ["cat", IMAGE, "files/size-1.bin"]]
        for args in commands + ([["export", IMAGE, out]] if self.exports else []):
            a = self.ask(*args)
            if a.code != code or message not in a.err or a.out:
                self.differs("refusal", "%s: exit %d" % (args[0], a.code),
                             ", want %d and %r: %s" % (code, message.decode(), tail(a.err)))
        if os.path.exists(out) and exported(out)[0]:
            self.differs("refusal", "export wrote files")
        a = self.ask("show-super", IMAGE)
        got = [a.code, a.out.decode("latin-1")]
        if got != self.linux("show-super", got):
            self.differs("refusal", "show-super: not as on Linux: exit %d" % a.code)


def first_difference(want, got):
    """The first line of @got that is not @want's."""
    want, got = want.splitlines(), got.splitlines()
    n = next((i for i, (w, g) in enumerate(zip(want, got)) if w != g), min(len(want), len(got)))
    line = lambda lines: ascii(lines[n].decode(errors="replace")) if n < len(lines) else "the end"
    return ": line %d is %s, not %s" % (n + 1, line(got), line(want))


class Copies:
    """The answers on damaged copies of a row's image, against those on the undamaged one: each command must end by
    itself, exit 0 comes with the same answer, and an exported file has the right content under its own name."""
    def __init__(self, row):
        self.row, self.out = row, os.path.join(row.directory, "export")
        self.commands = [["list", "-R", IMAGE], ["subvolumes", IMAGE]] + ([["export", IMAGE, self.out]] if row.exports else [])

    def answer(self, args, images):
        """The exit code, the output, and of an export the files with their content."""
        a = self.row.ask(*args, images=images)
        text = re.sub(rb"^(d \d+ \d+ )\S+( lost\+found)$", rb"\1-\2", a.out, flags=re.M)
        files = exported(self.out)[0] if args[0] == "export" else {}
        shutil.rmtree(self.out, ignore_errors=True)
        return a.code, text, files

    def run(self):
        row = self.row
        whole = [self.answer(args, row.images) for args in self.commands]
        copy = os.path.join(row.directory, "copy.img")
        first = self.row.images[0]
        for name, how in hostile.listing(first, hostile.seed(row.name)):
            hostile.mutate(first, copy, how)
            before = file_sha(copy)
            for args, right in zip(self.commands, whole):
                try:
                    a = self.answer(args, [copy] + row.images[1:])
                except (Crash, Hang) as e:
                    row.report.fail(type(e).__name__.lower(), row.name, "%s %s" % (name, args[0]), str(e))
                    break
                bad = [p for p, e in a[2].items() if p in right[2] and e["sha256"] != right[2][p]["sha256"]]
                if a[0] in (OK, right[0]) and a != right:
                    row.differs("%s %s" % (name, args[0]), "exit %d with another answer than the undamaged image" % a[0])
                elif bad:
                    row.differs("%s %s" % (name, args[0]), "exit %d, but wrong content in %s" % (a[0], esc(bad[0])))
                if a[0] == OPEN:
                    break  # the other commands open it the same way
            if file_sha(copy) != before:
                row.report.fail("image changed", row.name, name, "sha256")


def check(options):
    recording = options.command == "record"
    with tempfile.TemporaryDirectory(prefix="images.") as work:
        report = Report(read_expected(os.path.join(HERE, "expected.tsv"), volume_kinds(work)))
        bundle = Bundle(options.bundle, recording)
        unknown = set(options.row) - set(bundle.rows)
        if unknown:
            raise BadBundle("no such row: %s" % ", ".join(sorted(unknown)))
        chosen = [r for r in bundle.rows if not options.row or r in options.row]
        if options.command == "damage":
            chosen = [r for r in chosen if r not in REFUSED and r not in DAMAGED and r not in ACCEPTED]
        reader = Reader(os.path.abspath(options.bcm), options.limit)
        print("%s: %s" % (options.command, reader.ask(["version"]).out.decode().strip()), flush=True)
        reader.no_export = NO_EXPORT in reader.ask(["help"]).out
        if options.command != "damage":
            if reader.no_export:
                report.differs("*", "export", "not supported")
            report.complete("*", "export")
        hung = 0
        for name in chosen:
            asked, failed = reader.asked, len(report.failures)
            if hung == MAX_HANGS:
                report.fail("hang", name, "row", "not asked: %d rows hung before it" % hung)
                continue
            directory = os.path.join(work, name)
            os.mkdir(directory)
            try:
                row = Row(bundle, name, directory, reader, report, recording and os.path.abspath(options.bcachefs))
                (Copies(row) if options.command == "damage" else row).run()
            except (BadBundle, KeyError, OSError) as e:
                report.fail("bundle" if not isinstance(e, OSError) else "wrong answer", name, "row", "%s: %s" % (
                    type(e).__name__, e))
            except Hang as e:
                hung += 1
                if options.command == "damage":
                    report.fail("hang", name, "undamaged", str(e))
            except Crash as e:
                report.fail("crash", name, "undamaged", str(e))
            shutil.rmtree(directory, ignore_errors=True)
            print("%-20s %s  %d runs of bcm" % (name, "ok  " if len(report.failures) == failed else "FAIL",
                                                reader.asked - asked), flush=True)
        code = report.end()
        if code == 0 and recording:
            with open(os.path.join(options.bundle, ANSWERS), "w", encoding="utf-8") as f:
                json.dump({"schema": SCHEMA, "rows": bundle.answers}, f, indent=1, sort_keys=True)
        print("%s: %s: %d rows, %d runs of bcm%s" % (
            options.command, "FAILED" if code else "ok", len(chosen), reader.asked,
            "; EXPORT WAS NOT CHECKED: bcm does not support it yet" if reader.no_export else ""))
        return code


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("check", "damage", "record"))
    parser.add_argument("bundle")
    parser.add_argument("bcm")
    parser.add_argument("bcachefs", nargs="?", help="record only: upstream's program")
    parser.add_argument("--row", action="append", default=[], help="only this row (repeatable)")
    parser.add_argument("--limit", type=int, default=120, help="seconds one run of bcm may take (default: 120)")
    options = parser.parse_args(argv)
    if (options.command == "record") != bool(options.bcachefs):
        parser.error("BCACHEFS is needed by record, and only there")
    if options.command == "record" and options.row:
        parser.error("record takes every row")
    try:
        return check(options)
    except (BadBundle, Crash, Hang) as e:
        print("FAIL: %s" % e)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
