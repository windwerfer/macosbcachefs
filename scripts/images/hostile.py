#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Runs bcm on damaged copies of the images of a bundle: cut short, or with some bits changed (docs/test-images.md).

  hostile.py BUNDLE BCM [--wide] [--row ROW]... [--seeds N] [--jobs N]
  hostile.py BUNDLE BCM --row ROW --seed SEED --variant NAME    one of them again, as a recipe names it

bcachefs-test-images makes 32 variants of an image from a seed. Each must end without a crash, a hang, too much memory or a
change of the image, and no answer may pass off wrong data as right. What nobody can decide is counted, not hidden.
Exit codes: 0 all right, 1 a failure (each is named, with its recipe), 2 usage. As check.py, of which this is a part.
"""

import argparse
import collections
import concurrent.futures
import os
import re
import shutil
import struct
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import check  # noqa: E402
from bti import hostile, manifest, rows, superblock  # noqa: E402  check.py has set the path
from check import esc, unesc  # noqa: E402

DEFAULT = ("unclean",)  # for every push: its journal is replayed, and it is quick
CATS = 2  # files that an export did not give, and as many that it gave, read by cat
SAYS_DAMAGE = (check.OPEN, check.READ)  # the exit codes that say that the image is damaged, or not to be read
TOO_BIG, NAME = 8, 7  # a size past the limit; a name that the target does not take
NO_CHECKSUM = b"note: the superblock has no checksum"  # crates/bcm/src/report.rs
KILLED = 60  # seconds after its lost+found was made in which the format of an unclean row is surely killed (bti/build.py)
ZEROES = bytes(check.BLOCK)
NOTE, FOLDER = "note", "folder not verified"
SAID = re.compile(rb"^(?:bcm: )?(not read|not verified|not written|left out|too large|not supported|note): /(.*)$", re.M)
LAST_WORDS = re.compile(rb"^(?:bcm: )?Export (?:finished|stopped)", re.M)  # crates/bcm/src/ending.rs
JOURNAL_V1, JOURNAL_V2, MEMBERS_V2 = 0, 9, 11  # fields of the superblock (fs/format.rs)

SECTOR = 512
JSET_MAGIC = 0x245235c1a3625032  # with the first half of the internal UUID: how a journal entry begins (fs/sb/io.rs)
UUID, HEADER = 40, struct.Struct("<QQIIIIQ")  # its place in the superblock; an entry from byte 16, up to its last_seq
CRC32C, NO_FLUSH = 1, 1 << 5  # in the flags of an entry: the kind of its checksum, in the lowest 4 bits; it is no flush
UNSAFE = b"note: %s." % check.UNSAFE
REPLAYED = re.compile(rb"replaying entries \d+-(\d+)")  # fs/journal/read.rs, on stderr

# What nobody can decide, counted by these names
OLDER_SAID = "an older state, said with exit 6"
OLDER = "the state of the flush before the newest, with a note"
NOTED = "exit 0, other data in a file with a note (G22)"
UNNAMED = "export: missing, and only the exit code says so"
UNLISTED = "list: missing, and only the exit code says so"
LISTED = "list: another entry, and only the exit code says so"
UNVERIFIED = "rescue: other data under a name with .unverified"
UNCHECKED = "show-super: another field, and bcm says that the superblock has no checksum"
LIMITED = "the size it claims is past the limit of the output"
RECIPES = (UNNAMED, UNLISTED, LISTED, UNVERIFIED)  # said to be damaged, but worth a look

Task = collections.namedtuple("Task", "number seed name how")  # number: which image file of the row is damaged
Result = collections.namedtuple("Result", "task verdict failures undecided example runs peak")


def blocks(path, how=None):
    """The bytes of the file @path, changed as @how says (hostile.variants)."""
    kind, what = how or ("flip", ())
    left = what if kind == "truncate" else os.path.getsize(path)
    bits = what if kind == "flip" else ()
    at = 0
    with open(path, "rb") as f:
        while left > 0:
            block = bytearray(f.read(min(check.BLOCK, left)))
            if not block:
                return
            for bit in bits:
                if at <= bit // 8 < at + len(block):
                    block[bit // 8 - at] ^= 1 << bit % 8
            yield block
            at += len(block)
            left -= len(block)


def write(path, content):
    """The blocks @content as the file @path, with holes for zeroes."""
    with open(path, "wb") as f:
        for block in content:
            if ZEROES.startswith(block):
                f.seek(len(block), os.SEEK_CUR)
            else:
                f.write(block)
        f.truncate()


def holds(path, content):
    """Whether the file @path is the blocks @content."""
    with open(path, "rb") as f:
        return all(f.read(len(block)) == block for block in content) and not f.read(1)


def journal(path):
    """The byte ranges of the journal of the image @path, as its superblock lists them."""
    with open(path, "rb") as f:
        data = f.read(superblock.SB_OFFSET + check.BLOCK)
    sb = superblock.SB_OFFSET
    at, end = sb + superblock.SB_FIELDS, sb + superblock.length(data, sb)
    fields = {}
    while at < end:
        u64s, kind = struct.unpack_from("<II", data, at)
        if not u64s:
            break
        fields[kind] = data[at + 8:at + u64s * 8]
        at += u64s * 8
    # each member has the same length, given first; its bucket size in sectors is at 26 (fs/sb/members_format.rs)
    member = 8 + data[sb + 122] * struct.unpack_from("<H", fields[MEMBERS_V2])[0]
    bucket = struct.unpack_from("<H", fields[MEMBERS_V2], member + 26)[0] * 512
    numbers = [n for n, in struct.iter_unpack("<Q", fields.get(JOURNAL_V2, fields.get(JOURNAL_V1, b"")))]
    runs = zip(numbers[::2], numbers[1::2]) if JOURNAL_V2 in fields else ((n, 1) for n in numbers)
    return [(start * bucket, (start + n) * bucket) for start, n in runs if n]


def crc32c(data):
    crc = 0xffffffff
    for byte in data:
        crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ crc >> 8
    return crc ^ 0xffffffff


def crc_table():
    for n in range(256):
        for _ in range(8):
            n = n >> 1 ^ (0x82f63b78 if n & 1 else 0)
        yield n


CRC_TABLE = tuple(crc_table())


def entries(path, ranges):
    """(number, whether it is a flush, its bytes) of each whole entry in the journal of the image @path, which is in the byte
    @ranges."""
    with open(path, "rb") as f:
        f.seek(superblock.SB_OFFSET + UUID)
        magic = struct.unpack("<Q", f.read(8))[0] ^ JSET_MAGIC
        for start, end in ranges:
            f.seek(start)
            data = f.read(end - start)
            for at in range(0, len(data) - 16 - HEADER.size, SECTOR):
                found, seq, _, flags, u64s, _, last_seq = HEADER.unpack_from(data, at + 16)
                if found != magic or flags & 15 != CRC32C:
                    continue
                entry = data[at:at + 16 + HEADER.size + u64s * 8]
                if crc32c(entry[16:]) == struct.unpack_from("<I", entry)[0]:
                    yield seq, not flags & NO_FLUSH and last_seq != 0, entry


def no_checksum(path):
    """Whether the superblock of the image @path has no checksum."""
    with open(path, "rb") as f:
        return superblock.csum_type(f.read(superblock.SB_OFFSET + superblock.SB_FIELDS), superblock.SB_OFFSET) == 0


def seconds(mtime):
    return int(mtime.partition(".")[0])


def touches(how, ranges):
    """Whether the change @how is in one of the byte @ranges."""
    if how[0] == "truncate":
        return any(end > how[1] for _, end in ranges)
    return any(start <= bit // 8 < end for bit in how[1] for start, end in ranges)


def spoken(text):
    """path -> what bcm says of it in @text: a set of "not read" and so on. A path can hold ": ", which also ends it, so
    each beginning of a line up to one counts."""
    out = collections.defaultdict(set)
    for what, rest in SAID.findall(text):
        what = FOLDER if check.FOLDER_ONLY in rest else what.decode()
        for end in re.finditer(rb": ", rest):
            out[check.plain(rest[:end.start()])].add(what)
    return out


def missing_is_said(says, path):
    """Whether bcm @says that @path, or a folder it is in, is not all there."""
    while True:
        if says.get(path, set()) - {NOTE, FOLDER}:
            return True
        if not path:
            return False
        path = path.rpartition(b"/")[0]


def starts_as(path, entry):
    """Whether the data of @entry, if it is known, is the beginning of the file @path."""
    if entry["kind"] != "f" or entry["sha256"] == "-":
        return True
    with open(path, "rb") as f:
        return check.hashlib.sha256(f.read(entry["size"])).hexdigest() == entry["sha256"]


def could_be(whole, entry, born, path):
    """Whether @entry can be what format, killed at any time, had made of @whole, the entry of the manifest, in the
    filesystem that was @born then (seconds), from the file @path. It
    makes a file with its mode and a time of its own, writes the data, and sets the size and the right time last."""
    if whole is None or entry["kind"] != whole["kind"] or entry["target"] != whole["target"]:
        return False
    if entry["perm"] not in (whole["perm"], whole["perm"] & 0o777):  # an export leaves out setuid and the like
        return False
    if entry["mtime"] != whole["mtime"] and whole["mtime"] != manifest.UNKNOWN and \
            not born <= seconds(entry["mtime"]) <= born + KILLED:
        return False
    return entry["size"] <= whole["size"] and starts_as(path, entry)


class Target:
    """A row whose undamaged answers are known: from its manifest, and as recorded in the bundle, where check.py has
    compared them with the manifest."""
    def __init__(self, bundle, name, directory):
        entry = bundle.rows[name]
        if name in check.REFUSED or name in check.DAMAGED or name in check.PLANNED:
            raise check.BadBundle("%s is refused or damaged as it is: there is no right answer to compare with" % name)
        answers = bundle.answers.get(name, {})
        self.name, self.secret = name, bundle.secret(name)
        self.images = bundle.unpack(name, directory)
        self.unclean = "unclean" in entry["flags"]
        self.manifest = bundle.truth(name)
        try:
            self.listing = answers["list"].encode("latin-1")
            self.super = answers["show-super"].encode()
            data = {unesc(p): sha for p, sha in answers["export"].items()} if self.unclean else {
                p: e["sha256"] for p, e in self.manifest.items()}
        except KeyError as e:
            raise check.BadBundle("%s: no recorded answer to %s; make the bundle with --export" % (name, e)) from e
        self.empty = "empty" in entry["flags"]
        self.subvolumes = check.subvolumes(bundle.read(entry["ops"]) if entry["ops"] else b"")
        listed = check.without_lost_found(check.listed(self.listing))
        self.truth = {p: dict(e, sha256=data.get(p, "-")) for p, e in listed.items()}
        self.unchecked = [no_checksum(path) for path in self.images]
        self.journals = [journal(path) for path in self.images] if self.unclean else []
        written = [e for path, ranges in zip(self.images, self.journals) for e in entries(path, ranges)]
        *_, self.before, newest = [None, None] + sorted({seq for seq, flush, _ in written if flush})  # the last two flushes
        # What may be missing in the state of the flush before the newest: a file is there from the entry with its name on
        old, new = (b"".join(data for seq, _, data in written if self.before and low < seq <= high)
                    for low, high in ((0, self.before), (self.before, newest)))
        self.recent = {p for p in self.truth for name in (p.rpartition(b"/")[2],) if name in new and name not in old}
        self.tree = os.fsencode(rows.generate(name, directory)[0]) if self.unclean else b""  # what format was given
        self.born = seconds(check.listed(self.listing)[check.LOST_FOUND]["mtime"]) if self.unclean else 0

    def tasks(self, seeds):
        """The variants of each image file, from the generator's seed for it and @seeds - 1 more."""
        for number, path in enumerate(self.images):
            first = hostile.seed(os.path.basename(path)[:-len(".img")])
            for seed in [first] + ["%s:%d" % (first, n) for n in range(1, seeds)]:
                for name, how in hostile.listing(path, seed):
                    yield Task(number, seed, name, how)


class Attack:
    """All commands on one damaged copy, made in @directory."""
    def __init__(self, target, task, reader, directory):
        self.target, self.task, self.reader = target, task, reader
        self.out = os.path.join(directory, "out")
        self.images = [os.path.join(directory, os.path.basename(path)) for path in target.images]
        self.failures, self.codes = [], []
        self.undecided, self.example = collections.Counter(), {}
        # The journal of a filesystem that was shut down cleanly is not read, so no other state is right there.
        self.may_be_older = target.unclean and touches(task.how, target.journals[task.number])

    def content(self, number):
        return blocks(self.target.images[number], self.task.how if number == self.task.number else None)

    def fail(self, kind, command, text):
        self.failures.append((kind, command, text))

    def wrong(self, command, answer, text):
        self.fail("wrong answer", command, "exit %d: %s: %s" % (answer.code, text, check.tail(answer.err)))

    def count(self, what, command, text=""):
        self.undecided[what] += 1
        self.example.setdefault(what, ("%s: %s" % (command, text)).rstrip(": "))

    def ask(self, command, *args):
        """bcm's answer, None if it has none. An image that changed is put right again."""
        try:
            a = self.reader.ask([":".join(self.images) if arg == check.IMAGE else arg for arg in args], self.target.secret,
                                command != "cat")
        except check.Crash as e:
            self.fail(e.kind, command, str(e))
            return None
        finally:
            for number, path in enumerate(self.images):
                if not holds(path, self.content(number)):
                    self.fail("image changed", command, os.path.basename(path))
                    write(path, self.content(number))
        self.codes.append(a.code)
        if a.code == check.NOT_FOUND and command == "cat":
            pass  # cat() judges it
        elif a.code not in (check.OK, TOO_BIG, NAME) + SAYS_DAMAGE:
            self.wrong(command, a, "an exit code that does not say that the image is damaged")
        elif a.code and not a.err:
            self.wrong(command, a, "no message")
        elif a.code == check.OPEN and a.size:
            self.wrong(command, a, "output of a filesystem that was not opened")
        elif a.code == TOO_BIG:
            self.count(LIMITED, command, check.tail(a.err))
        return a

    def run(self):
        """The variant's result; Hang ends it at once."""
        for number, path in enumerate(self.images):
            write(path, self.content(number))
        verdict = None
        try:
            self.super()
            self.list()
            self.subvolumes()
            self.cat(self.export())
            self.rescue()
        except check.Hang as e:
            self.fail("hang", "run", str(e))
        if not self.failures:
            verdict = ("undecided" if any(self.undecided[what] for what in (OLDER, NOTED, UNCHECKED)) else
                       "right" if not any(self.codes) else
                       "refused" if set(self.codes) <= {check.OK, check.OPEN} else "damage said")
        return Result(self.task, verdict, self.failures, self.undecided, self.example, self.reader.asked,
                      self.reader.peak)

    def older(self, command, a, path, entry):
        """Whether @entry, None if it is missing, can be what @path was before the last changes: a file of the row that
        is not there yet, or not all of it. The answer @a has to say so: with a note if it is the state of the flush directly
        before the newest one of the undamaged journal, by the number that the engine gives, and then only what this journal
        names first after that flush may be missing; else it has to end with READ. If bcm knows
        of other damage alone, the state can also be newer than the right one, as nothing tells any more which changes in the
        btrees never got into the journal; then it has to name everything that is not right, whatever its age."""
        said = check.OLDER_STATE in a.err
        if said:
            right = a.code == check.READ
        else:
            replayed = {int(n) for n in REPLAYED.findall(a.err)}
            right = a.code in (check.OK, check.NOT_FOUND) and UNSAFE in a.err and replayed == {self.target.before} and (
                entry is not None or path in self.target.recent)
        if not self.may_be_older or not right:
            return False
        if entry is not None and not could_be(self.target.manifest.get(path), entry, self.target.born,
                                              os.path.join(self.target.tree, path)):
            return False
        self.count(OLDER_SAID if said else OLDER, command, esc(path) + ("" if entry else " is missing"))
        return True

    def super(self):
        a = self.ask("show-super", "show-super", check.IMAGE)
        if not a or a.code != check.OK or a.out == self.target.super:
            return
        difference = check.first_difference(self.target.super, a.out)
        if self.target.unchecked[self.task.number] and NO_CHECKSUM in a.err:
            self.count(UNCHECKED, "show-super", difference.lstrip(": "))
        else:
            self.wrong("show-super", a, "not the superblock" + difference)

    def list(self):
        a = self.ask("list", "list", "-R", check.IMAGE)
        if not a:
            return
        text = re.sub(rb"^(d \d+ \d+ )\S+( lost\+found)$", rb"\1-\2", a.out, flags=re.M) if self.target.empty else a.out
        if text == self.target.listing:
            return
        try:
            got = check.without_lost_found(check.listed(text))
        except ValueError as e:
            return self.wrong("list", a, "not a listing: %s" % e)
        truth = self.target.truth
        other = [p for p in sorted(set(truth) | set(got)) if p not in truth or p not in got or
                 any(truth[p][k] != got[p][k] for k in check.LISTED)]
        older = [p for p in other if self.older("list", a, p, dict(got[p], sha256="-") if p in got else None)]
        other = [p for p in other if p not in older]
        if a.code == check.OK:
            if other or not older:
                self.wrong("list", a, "%d entries are not right%s" % (
                    len(other), check.first_difference(self.target.listing, text)))
        elif a.code == check.READ:
            says = spoken(a.err)
            for path in other:
                if path not in got:
                    if not missing_is_said(says, path):
                        self.count(UNLISTED, "list", esc(path))
                elif not says.get(path, set()) - {NOTE}:
                    self.count(LISTED, "list", esc(path))

    def subvolumes(self):
        a = self.ask("subvolumes", "subvolumes", check.IMAGE)
        got = a and check.DELETED.sub(rb"\1", a.out)
        if a and a.code == check.OK and got != self.target.subvolumes:
            self.wrong("subvolumes", a, "not right" + check.first_difference(self.target.subvolumes, got))

    def exported(self, command, *options):
        """bcm's answer to an export, what it wrote, and what it says of which path."""
        a = self.ask(command, "export", *options, check.IMAGE, self.out)
        if a and a.code == check.READ and not LAST_WORDS.search(a.err):
            self.wrong(command, a, "no last words")
        try:
            got, lists = check.exported(self.out) if os.path.isdir(self.out) else ({}, b"")
        finally:
            shutil.rmtree(self.out, ignore_errors=True)
        return a, got, spoken((a.err if a else b"") + b"\n" + lists)

    def given(self, command, a, got, says):
        """That each entry in @got, under its real name, is right, or bcm @says something of it and ends with an error."""
        truth = check.copied(self.target.truth)
        for path, entry in sorted(got.items()):
            want, said = truth.get(path), says.get(path, set())
            wrong = ["is not in the image"] if want is None else [k for k in manifest.FIELDS if entry[k] != want[k]]
            named = said - {NOTE}
            if not wrong or named and a.code not in (check.OK, NAME):  # those two say that the image is good
                continue
            if NOTE in said and want and want["kind"] == entry["kind"] == "f" and wrong == ["sha256"]:
                self.count(NOTED, command, esc(path))
            elif not self.older(command, a, path, entry):
                self.wrong(command, a, "%s: %s: %s" % (
                    esc(path), ", ".join(wrong), "named, but not by the exit code" if named else "not a word of it"))

    def export(self):
        """The files to ask cat for: some that the export did not give, and some that it gave."""
        a, got, says = self.exported("export")
        truth = check.copied(self.target.truth)
        if a:
            self.given("export", a, got, says)
            for path in sorted(set(truth) - set(got)):
                if missing_is_said(says, path):
                    if a.code == check.OK and truth[path]["kind"] not in check.SPECIAL:
                        self.wrong("export", a, "%s: missing" % esc(path))
                elif self.older("export", a, path, None):
                    pass
                elif a.code in SAYS_DAMAGE + (TOO_BIG,):
                    if a.code == check.READ:
                        self.count(UNNAMED, "export", esc(path))
                else:
                    self.wrong("export", a, "%s: missing without a word" % esc(path))
        files = sorted(p for p, e in truth.items() if e["kind"] == "f")
        return check.spread([p for p in files if p not in got], CATS) + check.spread([p for p in files if p in got], CATS)

    def cat(self, files):
        for path in files:
            a = self.ask("cat", "cat", check.IMAGE, esc(path))
            want = self.target.truth[path]
            if a and a.code == check.NOT_FOUND and not self.older("cat", a, path, None):
                self.wrong("cat", a, "%s: it is in the image" % esc(path))
            if not a or a.code != check.OK or a.sha256 == want["sha256"]:
                continue
            if a.size == want["size"] and NOTE in spoken(a.err).get(path, set()):
                self.count(NOTED, "cat", esc(path))
            elif not self.older("cat", a, path, dict(want, size=a.size, sha256=a.sha256)):
                self.wrong("cat", a, "%s: other content, %d bytes" % (esc(path), a.size))

    def rescue(self):
        """What is saved has a name that says so, and is named; under a real name it must be right."""
        a, got, says = self.exported("rescue", "--rescue")
        if not a:
            return
        saved = {p for p, e in got.items() if e["kind"] != "d" and re.search(rb"\.(incomplete|unverified)", p.rpartition(b"/")[2])
                 and p not in self.target.truth}
        folders = {p for p, e in got.items() if e["kind"] == "d" and p in self.target.truth}  # for what is saved in them
        self.given("rescue", a, {p: e for p, e in got.items() if p not in saved | folders}, says)
        if saved and a.code == check.OK:
            self.wrong("rescue", a, "%d files saved from an image that is not said to be damaged" % len(saved))
        text = check.plain(a.err) + b"".join(says)
        good = {check.unverified(p): e["sha256"] for p, e in self.target.truth.items()}
        for path in sorted(saved):
            if path.rpartition(b"/")[2] not in text and not self.is_said(says, path):
                self.wrong("rescue", a, "%s: saved without a word" % esc(path))
            if path in good and good[path] != got[path]["sha256"]:
                self.count(UNVERIFIED, "rescue", esc(path))

    @staticmethod
    def is_said(says, saved):
        """Whether bcm @says something of the file that was @saved under another name."""
        return any(re.sub(rb"\.(incomplete|unverified)(-\d+)?", b"", saved) == p for p in says)


def attack(target, task, program, limit, memory, directory):
    with tempfile.TemporaryDirectory(dir=directory) as d:
        return Attack(target, task, check.Reader(program, limit, memory), d).run()


def attack_all(jobs, tasks, *args):
    """The result of each of @tasks, @jobs at a time; @args as attack() takes them, the target first."""
    target, *others = args
    if jobs == 1:
        for task in tasks:
            yield attack(target, task, *others)
        return
    pool = concurrent.futures.ProcessPoolExecutor(jobs)
    try:
        for f in [pool.submit(attack, target, task, *others) for task in tasks]:
            yield f.result()
    finally:
        pool.shutdown(cancel_futures=True)


class Tally:
    """What came of all variants."""
    def __init__(self):
        self.report, self.recipes = check.Report({}), []
        self.verdicts, self.undecided, self.variants = collections.Counter(), collections.defaultdict(list), 0
        self.hung = self.runs = self.peak = 0

    def add(self, target, r):
        name = "%s, image %d, seed %s, %s" % (target.name, r.task.number, r.task.seed, r.task.name)
        self.variants += 1
        self.runs += r.runs
        self.peak = max(self.peak, r.peak)
        self.verdicts[r.verdict or "failed"] += 1
        for kind, command, text in r.failures:
            self.report.fail(kind, name, command, text)
        self.hung += any(kind == "hang" for kind, _, _ in r.failures)
        for what, n in r.undecided.items():
            self.undecided[what].append((n, "%s: %s" % (name, r.example[what])))
        if r.failures or r.verdict == "undecided" or any(r.undecided[what] for what in RECIPES):
            self.recipes.append("%s\t%d\t%s\t%s" % (target.name, r.task.number, r.task.seed,
                                                    hostile.line(r.task.name, r.task.how).rstrip("\n")))

    def end(self):
        for what, where in sorted(self.undecided.items()):
            print("not decided: %s: %d times in %d variants, first in: %s" % (
                what, sum(n for n, _ in where), len(where), where[0][1]))
        if self.recipes:
            print("recipes: row, image, seed, variant, what, size or bits")
            print("\n".join(self.recipes))
        return self.report.end()


def run(options):
    bundle = check.Bundle(options.bundle, False)
    healthy = [r for r in bundle.rows if r not in check.REFUSED and r not in check.DAMAGED and r not in check.PLANNED]
    chosen = options.row or (healthy if options.wide else DEFAULT)
    unknown = set(chosen) - set(bundle.rows)
    if unknown:
        raise check.BadBundle("no such row: %s" % ", ".join(sorted(unknown)))
    program, tally, wanted = os.path.abspath(options.bcm), Tally(), 0
    print("hostile: %s" % check.Reader(program, options.limit).ask(["version"]).out.decode().strip(), flush=True)
    for name in chosen:
        with tempfile.TemporaryDirectory(prefix="hostile.") as work:
            target = Target(bundle, name, work)
            tasks = list(target.tasks(options.seeds))
            if options.seed:
                tasks = [Task(n, options.seed, *v) for n, path in enumerate(target.images)
                         for v in hostile.listing(path, options.seed)]
            if options.variant:
                tasks = [t for t in tasks if t.name == options.variant]
            wanted += len(tasks)
            before = collections.Counter(tally.verdicts)
            for result in attack_all(options.jobs, tasks, target, program, options.limit, options.memory << 20, work):
                tally.add(target, result)
                if tally.hung == check.MAX_HANGS:
                    break
            print("%-20s %s" % (name, ", ".join("%s %d" % v for v in sorted((tally.verdicts - before).items()))), flush=True)
        if tally.hung == check.MAX_HANGS:
            tally.report.fail("hang", name, "run", "not all was asked: %d variants hung" % tally.hung)
            break
    if not wanted:
        raise check.BadBundle("no such variant")
    code = tally.end()
    print("hostile: %s: %d variants of %d rows, %d runs of bcm, at most %d MiB of memory: %s" % (
        "FAILED" if code else "ok", tally.variants, len(chosen), tally.runs, tally.peak >> 20,
        ", ".join("%s %d" % v for v in sorted(tally.verdicts.items()))))
    return code


def positive(text):
    if int(text) < 1:
        raise ValueError(text)
    return int(text)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("bundle")
    parser.add_argument("bcm")
    which = parser.add_mutually_exclusive_group()
    which.add_argument("--wide", action="store_true", help="every row that is not refused or damaged as it is")
    which.add_argument("--row", action="append", default=[], help="only this row (repeatable)")
    parser.add_argument("--seeds", type=positive, default=1, help="how many times 32 variants of each image file (default: 1)")
    parser.add_argument("--seed", help="this seed instead")
    parser.add_argument("--variant", help="only the variants of this name")
    parser.add_argument("--jobs", type=positive, default=1, help="variants at a time (default: 1)")
    parser.add_argument("--limit", type=positive, default=60, help="seconds one run of bcm may take (default: 60)")
    parser.add_argument("--memory", type=positive, default=check.MAX_MEMORY >> 20,
                        help="MiB of memory one run may hold (default: %(default)s)")
    options = parser.parse_args(argv)
    check.keep_out_of_tmp()
    os.environ.setdefault("TMPDIR", tempfile.gettempdir())  # for the processes of --jobs
    try:
        return run(options)
    except (check.BadBundle, check.Crash, check.Hang) as e:
        print("FAIL: %s" % e)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
