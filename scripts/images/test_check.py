#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests of check.py, with a stand-in for bcm that tells the truth, or one lie at a time. No engine and no real image:
the image files hold a few bytes, their trees and manifests are bcachefs-test-images's own.
Linux only (a Mac's disk does not take the row `names`). Run by scripts/images/test-check.sh."""

import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import types
import unittest
from unittest import mock

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import check  # noqa: E402
from bti import build, manifest, pack, rows  # noqa: E402  check.py has set the path

ROWS = ["v1.40-plain", "names", "v1.37-empty", "casefold", "multi-2dev", "encrypted", "unclean", "snapshots", "symlinks",
        "smoke-mixed", "future-minor-ok", "future-major", "damaged-dirent"]
SUPER = "".join("Field %d: value\n" % i for i in range(check.MIN_SUPER_LINES))
UPSTREAM = "#!/bin/sh\ncat <<'END'\n%sDevice 0: the host's disk\nEND\n" % SUPER
GHOST = "/mixed/ghost: no such inode\n"
LOST = {"path": "lost+found", "kind": "d", "perm": 0o700, "size": 0, "mtime": "1.000000000", "sha256": "-", "target": ""}
LIMIT = "20"

# (what is tried, row, the lie, the failure it must give). Together they try each comparison of check.py.
LIES = [
    ("super: a line", "v1.40-plain", {"command": "show-super", "out": ["Field 7: value", "Field 7: other"]},
     "wrong answer: v1.40-plain: show-super: not upstream's text: line 8"),
    ("super: exit code", "v1.40-plain", {"command": "show-super", "code": 6}, "show-super: exit 6 instead of 0"),
    ("super of a refused image", "future-major", {"command": "show-super", "code": 6}, "refusal: show-super: not as on Linux"),
    ("list: exit code", "v1.40-plain", {"command": "list", "code": 6}, "list: exit 6 instead of 0"),
    ("list: an entry is missing", "v1.40-plain", {"command": "list", "out": [r"^[^\n]* modes/readonly\n", ""]},
     "only in image: modes/readonly"),
    ("list: an entry too many", "v1.40-plain", {"command": "list", "out": [r"\Z", "d 0755 0 1.000000000 more\n"]},
     "only in bcm: more"),
    ("list: kind", "v1.40-plain", {"command": "list", "out": [r"^f(?=[^\n]* modes/readonly$)", "p"]},
     "modes/readonly: kind image f, bcm p"),
    ("list: mode", "v1.40-plain", {"command": "list", "out": [r"0444(?=[^\n]* modes/readonly$)", "0445"]},
     "modes/readonly: perm image 0444, bcm 0445"),
    ("list: size", "v1.40-plain", {"command": "list", "out": [r"3(?= \S+ modes/readonly$)", "4"]},
     "modes/readonly: size image 3, bcm 4"),
    ("list: time", "v1.40-plain", {"command": "list", "out": [r"\S+(?= modes/readonly$)", "7.000000000"]},
     "modes/readonly: mtime image"),
    ("list: a link's target", "v1.40-plain", {"command": "list", "out": ["-> nowhere", "-> somewhere"]},
     "links/dangling: target image nowhere/at/all, bcm somewhere/at/all"),
    ("list: order", "v1.40-plain", {"command": "list", "out": [r"\A([^\n]*\n)([^\n]*\n)", r"\2\1"]},
     "list: not the text from Linux"),
    ("list: no listing", "v1.40-plain", {"command": "list", "out": [r"\A", "nonsense\n"]}, "list: not a listing"),
    ("list: only Linux knows it", "snapshots", {"command": "list", "out": [r"\S+(?= vol$)", "7.000000000"]},
     "list: not the text from Linux"),
    ("list of an unclean image: nothing", "unclean", {"command": "list", "out": [r"\A.*\Z", ""]}, "list: nothing listed"),
    ("list of an unclean image: strange", "unclean", {"command": "list", "out": [r"\Z", "d 0755 0 1.000000000 more\n"]},
     "only in bcm: more"),
    ("list of an unclean image: mode", "unclean", {"command": "list", "out": [r"0644", "0600"]}, "perm image 0644, bcm 0600"),
    ("list of a damaged image: success", "damaged-dirent", {"command": "list", "code": 0}, "list: exit 0 instead of 6"),
    ("list of a damaged image: silence", "damaged-dirent", {"command": "list", "err": "damaged"},
     "list: the damaged /mixed/ghost is not named"),
    ("list of a damaged image: healthy one missing", "damaged-dirent",
     {"command": "list", "out": [r"^[^\n]* mixed/file-3.txt\n", ""]}, "only in image: mixed/file-3.txt"),
    ("a downgrade is not mentioned", "future-minor-ok", {"command": "list", "err": ""}, "says nothing of: Version downgrade"),
    ("cat: content", "v1.40-plain", {"command": "cat", "args": "modes/readonly", "out": ["ro", "rw"]},
     "cat: modes/readonly: other content"),
    ("cat: exit code", "v1.40-plain", {"command": "cat", "args": "modes/readonly", "code": 6},
     "cat: modes/readonly: other content: exit code 6"),
    ("cat: no such file, success", "v1.40-plain", {"command": "cat", "args": "/no such/file", "code": 0},
     "cat: exit 0 instead of 5"),
    ("cat: no such file, output", "v1.40-plain", {"command": "cat", "args": "/no such/file", "out": [r"\Z", "x"]},
     "cat: output for a file that is not there"),
    ("cat: the damaged entry", "damaged-dirent", {"command": "cat", "args": "ghost", "code": 0},
     "cat: exit 0 for the damaged entry"),
    ("cat: another case", "casefold", {"command": "cat", "args": "README.TXT", "code": 5}, "cat: README.TXT: other content"),
    ("cat of an unclean image", "unclean", {"command": "cat", "args": "d0/", "out": [r"\Z", "x"]}, "other content"),
    ("subvolumes: a line", "snapshots", {"command": "subvolumes", "out": ["ro,snapshot", "snapshot"]},
     "subvolumes: not those that were made: line 2"),
    ("subvolumes: exit code", "snapshots", {"command": "subvolumes", "code": 6}, "subvolumes: exit 6 instead of 0"),
    ("no passphrase", "encrypted", {"command": "list", "code": 0}, "passphrase: no passphrase: exit 0"),
    ("the passphrase is printed", "encrypted", {"command": "list", "err": rows.PASSPHRASE.decode()},
     "passphrase: no passphrase: it was printed"),
    ("one of two images", "multi-2dev", {"command": "list", "args": r"\A[^:]*-1.img", "code": 0}, "multi-2dev-1.img alone: exit 0"),
    ("one of two images, other code", "multi-2dev", {"command": "list", "args": r"\A[^:]*-1.img", "code": 6}, "on Linux 4"),
    ("refusal: success", "future-major", {"command": "subvolumes", "code": 0}, "refusal: subvolumes: exit 0, want 4"),
    ("refusal: another message", "future-major", {"command": "cat", "err": "no"}, "refusal: cat: exit 4, want 4 and 'Unsupp"),
    ("refusal: output", "future-major", {"command": "list", "out": [r"\Z", "x"]}, "refusal: list: exit 4, want 4"),
    ("a write to the image", "v1.40-plain", {"command": "subvolumes", "write": 1},
     "image changed: v1.40-plain: subvolumes: v1.40-plain.img"),
    ("a write, then a crash", "v1.40-plain", {"command": "subvolumes", "write": 1, "crash": 1},
     "image changed: v1.40-plain: subvolumes: v1.40-plain.img"),
    ("a crash", "v1.40-plain", {"command": "subvolumes", "crash": 1}, "crash: v1.40-plain: subvolumes: subvolumes"),
    ("an unknown exit code", "v1.40-plain", {"command": "subvolumes", "code": 101}, "crash: v1.40-plain: subvolumes"),
]

READONLY = "p = d + '/modes/readonly'; os.chmod(p, 0o644); "
EXPORT_LIES = [
    ("exit code", "v1.40-plain", {"code": 3}, "export: exit 3 instead of 0"),
    ("a file is missing, in silence", "v1.40-plain", {"tree": READONLY + "os.unlink(p)"},
     "missing without a word: modes/readonly"),
    ("a file is missing", "v1.40-plain", {"tree": READONLY + "os.unlink(p)", "code": 7, "err": "no room for /modes/readonly"},
     "wrong answer: v1.40-plain: export: missing modes/readonly"),
    ("a file too many", "v1.40-plain", {"tree": "open(d + '/more', 'w').close()"}, "export: only in bcm: more"),
    ("content", "v1.40-plain", {"tree": READONLY + "open(p, 'w').write('rw\\n')"}, "modes/readonly: sha256 image"),
    ("size", "v1.40-plain", {"tree": READONLY + "open(p, 'a').write('x')"}, "modes/readonly: size image 3, bcm 4"),
    ("mode", "v1.40-plain", {"tree": READONLY}, "modes/readonly: perm image 0444, bcm 0644"),
    ("time", "v1.40-plain", {"tree": READONLY + "os.utime(p)"}, "modes/readonly: mtime image"),
    ("a directory's time", "v1.40-plain", {"tree": "os.utime(d + '/modes')"}, "export: modes: mtime image"),
    ("a link's target", "v1.40-plain",
     {"tree": "p = d + '/links/dangling'; os.unlink(p); os.symlink('else', p)"}, "links/dangling: target image"),
    ("a pipe is not counted", "v1.40-plain", {"err": ""}, "export: 0 special files counted, not 1"),
    ("a pipe is copied", "v1.40-plain", {"tree": "os.mkfifo(d + '/special-fifo')"},
     "expectation: v1.40-plain: export: did not occur, so correct or remove its line in expected.tsv: missing special-fifo"),
    ("a refused image", "future-major", {"tree": "os.mkdir(d); open(d + '/x', 'w').close()"}, "refusal: export wrote files"),
    ("a damaged image: success", "damaged-dirent", {"code": 0}, "export: exit 0 instead of 6"),
    ("a damaged image: silence", "damaged-dirent", {"err": ""}, "export: the damaged /mixed/ghost is not named"),
    ("an unclean image: content", "unclean", {"tree": "[open(os.path.join(d, 'd1', n), 'a').write('x') for n in "
                                                    "os.listdir(d + '/d1')]"}, "sha256 image"),
    ("a write to the image", "v1.40-plain", {"write": 1}, "image changed: v1.40-plain: export: v1.40-plain.img"),
]


def run(*args):
    """(exit code, output) of check.py with @args."""
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = check.main(list(args))
    return code, out.getvalue()


class Test(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        check.keep_out_of_tmp()
        cls.dir = tempfile.mkdtemp(prefix="test-check.")
        cls.addClassCleanup(shutil.rmtree, cls.dir)
        cls.state, cls.build, cls.bundle = [os.path.join(cls.dir, n) for n in ("state", "build", "bundle")]
        os.makedirs(os.path.join(cls.state, "blobs"))
        cls.program = os.path.join(cls.dir, "bcm")
        with open(os.path.join(HERE, "fake_bcm.py"), encoding="utf-8") as f:
            text = f.read().replace("#!/usr/bin/env python3", "#!%s -IS" % sys.executable, 1)
        cls.write(cls.program, text, 0o755)
        cls.upstream = os.path.join(cls.dir, "bcachefs")
        cls.write(cls.upstream, UPSTREAM, 0o755)
        env = mock.patch.dict(os.environ, {"FAKE_BCM": cls.state})
        env.start()
        cls.addClassCleanup(env.stop)
        os.environ.pop("GITHUB_ACTIONS", None)
        cls.make_build()
        cls.lie()
        # As bundle.sh does it, but for the building itself: a stand-in generator copies what make_build made.
        cls.bti = os.path.join(cls.dir, "bti")
        cls.write(cls.bti, "import json, os, shutil, sys\nsys.path.insert(0, %r)\n"
                           "from bti.cli import main\nargs = sys.argv[1:]\n"
                           "if args[0] == 'build':\n"
                           "    json.dump(args, open(%r, 'w'))\n"
                           "    shutil.copytree(%r, args[args.index('--out') + 1])\n"
                           "else:\n    sys.exit(main())\n"
                  % (os.path.join(check.GENERATOR, "lib"), os.path.join(cls.dir, "args.json"), cls.build))
        with mock.patch.object(check, "BTI", cls.bti):
            cls.made = run("bundle", cls.bundle, cls.program, cls.upstream, "--profile", "windi-bundle", "--add-row",
                           "symlinks", "--fixture-bin", "/fixture", "--export", "--limit", LIMIT)
        # The same with one cat for each row: enough, and quick, where cat tells the truth.
        cls.quick = os.path.join(cls.dir, "quick")
        shutil.copytree(cls.bundle, cls.quick)
        with mock.patch.object(check, "CATS", 1), contextlib.redirect_stdout(io.StringIO()):
            check.check(types.SimpleNamespace(command="bundle", bundle=cls.quick, bcm=cls.program, limit=int(LIMIT),
                                              export=True), cls.upstream)

    @staticmethod
    def write(path, text, mode=0o644):
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
        os.chmod(path, mode)

    @classmethod
    def lie(cls, *lies):
        cls.write(os.path.join(cls.state, "lies.json"), json.dumps(lies))

    @classmethod
    def make_build(cls):
        """What `bti build` leaves, with image files of a few bytes, and what the stand-in for bcm answers."""
        index = {"schema": build.SCHEMA, "rows": {}}
        truths = {}
        for name in ROWS:
            d, base = os.path.join(cls.build, name), rows.base_of(name)
            os.makedirs(d)
            entry = index["rows"][name] = dict(build.row_entry(name, None, True), status="built")
            if name in rows.ROWS:
                tree, truths[name] = rows.generate(name, d)
                for path, e in manifest.manifest(tree).items():
                    if e["kind"] == "f":
                        shutil.copyfile(os.path.join(os.fsencode(tree), path), os.path.join(cls.state, "blobs", e["sha256"]))
                shutil.rmtree(tree)
                entry["manifest"] = name + "/manifest.tsv"
            secret = rows.passphrase(name)
            if secret:
                with open(os.path.join(d, "passphrase"), "wb") as f:
                    f.write(secret)
                entry["passphrase"] = name + "/passphrase"
            if os.path.exists(os.path.join(d, "ops.txt")):
                entry["ops"] = name + "/ops.txt"
            images = build.images_of(name, d)
            for image in images:
                cls.write(image, "stand-in for %s\n" % os.path.basename(image))
            entry["images"] = build.image_entries(images)
            cls.write_answers(name, truths[base or name], entry, secret, len(images))
        with open(os.path.join(cls.state, "blobs", check.hashlib.sha256(b"").hexdigest()), "wb"):
            pass
        build.write_index(cls.build, index)

    @classmethod
    def write_answers(cls, name, truth, entry, secret, images):
        entries = [LOST] + [
            {"path": manifest.esc(p), "kind": e["kind"], "perm": e["perm"], "size": e["size"], "sha256": e["sha256"],
             "mtime": "2.000000000" if e["mtime"] == "-" else e["mtime"], "target": manifest.esc(e["target"] or b"")}
            for p, e in sorted(truth.items())]
        if name == "unclean":  # the format was killed: only the first files, and one of them cut short
            files = [e for e in entries if e["kind"] == "f"][:1000]
            files[-1] = dict(files[-1], size=0, sha256=check.hashlib.sha256(b"").hexdigest())
            entries = sorted([e for e in entries if e["kind"] == "d"] + files, key=lambda e: e["path"])
        damaged = name in check.DAMAGED
        refusal = check.REFUSED.get(name)
        cls.write(os.path.join(cls.state, name + ".json"), json.dumps({
            "entries": entries, "images": images, "super": SUPER, "secret": secret.decode(),
            "code": check.READ if damaged else 0,
            "says": GHOST if damaged else check.ACCEPTED[name].decode() + "\n" if name in check.ACCEPTED else "",
            "refusal": refusal and [refusal[0], refusal[1].decode()],
            "casefold": name == "casefold",
            "subvolumes": "1 - 0 0 /\n" if name != "snapshots" else
                          "1 - 0 0 /\n2 ro,snapshot 1 1 /snaps/s1\n3 snapshot 1 1 /snaps/s2\n4 - 0 1 /vol\n"
                          "5 ro,snapshot 4 4 /vol/x/nested-snap\n6 ro,snapshot 1 1 /snaps/s3\n",
            "listing": "".join("%s %04o %d %s %s%s\n" % (e["kind"], e["perm"], e["size"], e["mtime"], e["path"],
                                                         " -> " + e["target"] if e["kind"] == "l" else "") for e in entries),
        }))

    def setUp(self):
        self.lie()

    def check(self, *args):
        return run("check-bundle", self.bundle, self.program, "--limit", LIMIT, *args)

    def check_quickly(self, *args):
        with mock.patch.object(check, "CATS", 1):
            return run("check-bundle", self.quick, self.program, "--limit", LIMIT, *args)

    def assert_fails(self, text, result):
        code, out = result
        self.assertEqual(code, 1, out)
        self.assertIn(text, "\n".join(line for line in out.splitlines() if line.startswith("FAIL: ")))

    def copy(self):
        path = os.path.join(self.dir, "copy")
        self.addCleanup(shutil.rmtree, path)
        shutil.copytree(self.bundle, path)
        return path

    def edit(self, path, change):
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
        change(data)
        self.write(path, json.dumps(data))

    def test_bundle(self):
        code, out = self.made
        self.assertEqual(code, 0, out)
        self.assertIn("bundle: ok: %d rows" % len(ROWS), out)
        self.assertNotIn("NOT CHECKED", out)
        self.assertFalse(os.path.exists(self.bundle + ".build"))
        with open(os.path.join(self.dir, "args.json"), encoding="utf-8") as f:
            self.assertEqual(json.load(f), ["build", "--out", self.bundle + ".build", "--bcachefs-bin", self.upstream,
                                            "--fixture-bin", "/fixture", "--profile", "windi-bundle", "--row", "symlinks"])

    def test_truth_passes(self):
        code, out = self.check()
        self.assertEqual(code, 0, out)
        self.assertIn("EXPORT WAS NOT CHECKED", out)
        code, out = self.check("--export")
        self.assertEqual(code, 0, out)
        self.assertNotIn("EXPORT WAS NOT CHECKED", out)

    def test_each_lie_is_found(self):
        for what, row, lie, failure in LIES:
            with self.subTest(what):
                self.lie(lie)
                self.assert_fails(failure, (self.check if lie["command"] == "cat" else self.check_quickly)("--row", row))

    def test_each_wrong_export_is_found(self):
        for what, row, lie, failure in EXPORT_LIES:
            with self.subTest(what):
                self.lie(dict(lie, command="export"))
                self.assert_fails(failure, self.check_quickly("--row", row, "--export"))
                self.assertEqual(self.check_quickly("--row", row)[0], 0, "export ran without --export")

    def test_hang(self):
        self.lie({"command": "subvolumes", "hang": 1})
        self.assert_fails("hang: v1.40-plain: subvolumes: subvolumes",
                          run("check-bundle", self.bundle, self.program, "--row", "v1.40-plain", "--limit", "2"))

    def test_no_bundle_with_a_wrong_answer(self):
        out = os.path.join(self.dir, "bad")
        self.addCleanup(shutil.rmtree, out)
        self.lie({"command": "cat", "args": "modes/readonly", "out": ["ro", "rw"]})
        with mock.patch.object(check, "BTI", self.bti):
            self.assert_fails("modes/readonly", run("bundle", out, self.program, self.upstream, "--profile", "x"))
        self.assertFalse(os.path.exists(os.path.join(out, check.ANSWERS)))
        self.assert_fails("answers.json", run("check-bundle", out, self.program))

    def test_failed_build(self):
        with mock.patch.object(check, "BTI", os.path.join(self.dir, "none")), contextlib.redirect_stderr(io.StringIO()):
            self.assert_fails("bti build: exit code", run("bundle", os.path.join(self.dir, "new"), self.program,
                                                          self.upstream, "--profile", "x"))

    def test_where_a_bundle_goes(self):
        for out, failure in ((self.bundle, "is there already"), ("/var/tmp/elsewhere", "is not below")):
            self.assert_fails(failure, run("bundle", out, self.program, self.upstream, "--profile", "x"))

    def test_bad_bundles(self):
        def swap(path):
            shutil.copyfile(os.path.join(path, "names.img.gz"), os.path.join(path, "v1.40-plain.img.gz"))

        def cut(path):
            os.truncate(os.path.join(path, "v1.40-plain.img.gz"), 30)

        def other_truth(path):
            shutil.copyfile(os.path.join(path, "names.tsv"), os.path.join(path, "v1.40-plain.tsv"))

        def no_rows(path):
            self.edit(os.path.join(path, "index.json"), lambda d: d.update(rows={}))

        def other_schema(path):
            self.edit(os.path.join(path, check.ANSWERS), lambda d: d.update(schema=0))

        def no_answer(path):
            self.edit(os.path.join(path, check.ANSWERS), lambda d: d["rows"]["v1.40-plain"].pop("list"))

        for damage, failure in ((swap, "is not the image"), (cut, "BadBundle"), (other_truth, "is not the manifest"),
                                (no_rows, "names no rows"), (other_schema, "schema 0"), (no_answer, "no recorded answer")):
            with self.subTest(damage.__name__):
                path = self.copy()
                damage(path)
                self.assert_fails(failure, run("check-bundle", path, self.program, *(
                    [] if damage in (no_rows, other_schema) else ["--row", "v1.40-plain"])))
                self.doCleanups()
        self.assert_fails("no such row", self.check("--row", "nothing"))

    def test_a_mac(self):
        """What a Mac's volume does not take (expected.tsv), on a stand-in that leaves it out."""
        left_out = {"command": "export", "code": 7, "tree":
                    "b = os.fsencode(d) + b'/n/'; t = os.stat(b).st_mtime_ns; "
                    "[os.unlink(b + n) for n in (b'bad-utf8-\\xff\\xfe', b'trunc-\\xe2\\x82', b'Readme')]; "
                    "os.utime(b, ns=(t, t))",
                    "err": "left out: /n/bad-utf8-\\xff\\xfe /n/trunc-\\xe2\\x82 /n/Readme\n"}
        row = ("--row", "names", "--export")
        volume = [key[2] for key in check.read_expected(os.path.join(HERE, "expected.tsv"), "macos") if key[0] == "*"]
        self.assertEqual(len(volume), 4)
        self.lie(left_out)
        self.assert_fails("missing n/Readme", self.check_quickly(*row))
        with mock.patch.object(check, "SYSTEM", "macos"):
            with mock.patch.object(check, "volume", return_value=volume):
                code, out = self.check_quickly(*row)
                self.assertEqual(code, 0, out)
                for line in volume:
                    self.assertIn("the volume exported to: " + line, out)
                self.lie()
                self.assert_fails("names: export: did not occur", self.check_quickly(*row))
                self.lie(dict(left_out, err=""))
                self.assert_fails("missing without a word: n/Readme", self.check_quickly(*row))
            self.lie(left_out)
            for line in volume:  # each guess about the volume, when it is wrong
                other = line.partition(": ")[0] + ": something else"
                with mock.patch.object(check, "volume", return_value=[other if v == line else v for v in volume]):
                    self.assert_fails("wrong answer: *: volume: " + other, self.check_quickly(*row))
                with mock.patch.object(check, "volume", return_value=[v for v in volume if v != line]):
                    self.assert_fails("expectation: *: volume: did not occur", self.check_quickly(*row))
            self.assertEqual(self.check_quickly("--row", "names")[0], 0, "the volume was tried without --export")

    def test_volume(self):
        """What is found out about a volume, on stand-ins for the system calls."""
        self.assertEqual(check.volume(self.dir), [])
        make, there = open, os.path.lexists

        def refuses_bytes(path, *args, **kwargs):
            if b"\xff" in os.fsencode(path):
                raise OSError(check.errno.EILSEQ, "")
            return make(path, *args, **kwargs)

        with mock.patch("builtins.open", refuses_bytes):
            self.assertEqual(check.volume(self.dir), ["a name that is not UTF-8: refused with EILSEQ"])
        with mock.patch.object(check.os, "symlink", side_effect=OSError(check.errno.ENAMETOOLONG, "")):
            self.assertEqual(check.volume(self.dir), ["a link target of 4095 bytes: refused with ENAMETOOLONG"])
        with mock.patch.object(check.os.path, "lexists", lambda p: there(p) or b"Readme" in os.fsencode(p)):
            self.assertEqual(check.volume(self.dir), ["README and Readme: one name"])
        listed = os.listdir
        with mock.patch.object(check.os, "listdir", lambda d: [
                n.replace(check.COMPOSED, check.DECOMPOSED) if isinstance(n, bytes) else n for n in listed(d)]):
            self.assertEqual(check.volume(self.dir), ["a composed name: comes back as e\\xcc\\x81"])

    def test_nothing_is_left_out(self):
        """A check that is not made here, but was when the bundle was made."""
        with mock.patch.object(check, "CATS", 3):
            self.assert_fails("runs: cat: 4 runs of bcm, on Linux", self.check("--row", "v1.40-plain"))
        with mock.patch.object(check.Row, "locked", lambda row: None):
            self.assert_fails("runs: passphrase: 0 runs of bcm, on Linux 2", self.check("--row", "encrypted"))

    def test_spread(self):
        for n in (0, 1, 39, 40, 41, 79, 1000):
            got = check.spread(list(range(n)), 40)
            self.assertEqual(len(set(got)), min(n, 40))
            self.assertEqual(got, sorted(got))

    def test_a_link_has_the_mode_of_the_host(self):
        entry = {"kind": "l", "perm": 0o755, "size": 1, "mtime": "1.0", "sha256": "-", "target": b"x"}
        with mock.patch.object(check.manifest, "manifest", return_value={b"l": entry}):
            self.assertEqual(check.exported(self.dir)[0][b"l"]["perm"], 0o777)

    def test_a_mounted_tree(self):
        """The generator's tree stands in for the mount."""
        row, d = "v1.40-plain", os.path.join(self.dir, "mounted")
        os.makedirs(d)
        tree, _ = rows.generate(row, d)
        with open(os.path.join(self.state, row + ".json"), encoding="utf-8") as f:
            text = json.load(f)["listing"]
        text = "".join(line for line in text.splitlines(True) if not line.endswith(" lost+found\n"))

        def ask(*args):
            stdin = types.SimpleNamespace(buffer=io.BytesIO(text.encode()))
            with mock.patch.object(check.sys, "stdin", stdin):
                return run("mounted", self.bundle, row, tree, *args)

        for args in ((), ("--copy",)):
            self.assertEqual(ask(*args)[0], 0, ask(*args)[1])
        os.chmod(os.path.join(tree, "modes/readonly"), 0o644)
        self.assert_fails("v1.40-plain: modes/readonly: perm bcm 0444, folder 0644", ask())
        self.assertEqual(ask("--copy")[0], 0)
        self.write(os.path.join(tree, "modes/readonly"), "rw\n", 0o444)
        self.assert_fails("modes/readonly: sha256 bcm", ask("--copy"))
        real = check.file_sha

        def sha(path):
            if path.endswith(b"readonly"):
                raise OSError(check.errno.EIO, "damaged")
            return real(path)

        with mock.patch.object(check, "file_sha", sha):
            self.assert_fails("modes/readonly: EIO, not readable", ask())

    def test_a_mounted_link_that_macos_would_cut(self):
        """Only the error passes, and only for that link; Linux gives the whole target."""
        row, d, real = "symlinks", os.path.join(self.dir, "mounted-links"), os.readlink
        os.makedirs(d)
        tree, _ = rows.generate(row, d)
        with open(os.path.join(self.state, row + ".json"), encoding="utf-8") as f:
            listing = json.load(f)["listing"]
        listing = "".join(line for line in listing.splitlines(True) if not line.endswith(" lost+found\n"))

        def ask(answer, text=listing):
            stdin = types.SimpleNamespace(buffer=io.BytesIO(text.encode()))
            with mock.patch.object(check.sys, "stdin", stdin), mock.patch.object(check.os, "readlink", answer):
                return run("mounted", self.bundle, row, tree)

        def refuses(path, code=check.errno.ENAMETOOLONG, name=b"/long-target"):
            if os.fsencode(path).endswith(name):
                raise OSError(code, "refused")
            return real(path)

        code, out = ask(refuses)
        self.assertEqual(code, 0, out)
        for answer in (real, lambda path: real(path)[:1023]):
            self.assert_fails("symlinks/long-target: no error, not ENAMETOOLONG", ask(answer))
        self.assert_fails("symlinks/long-target: EIO, not ENAMETOOLONG", ask(lambda p: refuses(p, check.errno.EIO)))
        self.assert_fails("symlinks/dangling: ENAMETOOLONG, not readable", ask(
            lambda p: refuses(refuses(p) and p, name=b"/dangling")))
        unlisted = "".join(line for line in listing.splitlines(True) if " symlinks/long-target -> " not in line)
        self.assert_fails("symlinks/long-target: bcm does not list it", ask(refuses, unlisted))

    def test_a_mounted_damaged_entry(self):
        """Only a file that shows nothing of the damaged one and cannot be read passes; a file of this disk plays it."""
        row, d, real = "damaged-dirent", os.path.join(self.dir, "mounted-damaged"), check.file_sha
        os.makedirs(d)
        tree, _ = rows.generate(rows.base_of(row), d)
        ghost = os.path.join(tree, "mixed/ghost")
        before = os.stat(os.path.dirname(ghost)).st_mtime_ns
        with open(os.path.join(self.state, row + ".json"), encoding="utf-8") as f:
            listing = json.load(f)["listing"]
        listing = "".join(line for line in listing.splitlines(True) if not line.endswith(" lost+found\n"))

        def stand_in(text="?", mode=0, mtime=0):
            if os.path.exists(ghost):
                os.remove(ghost)
            self.write(ghost, text)
            os.utime(ghost, (0, mtime))
            os.chmod(ghost, mode)
            os.utime(os.path.dirname(ghost), ns=(0, before))

        def ask(code=check.errno.EIO):
            def sha(path):
                if path.endswith(b"/ghost") and code:
                    raise OSError(code, "refused")
                return "-" if path.endswith(b"/ghost") else real(path)

            stdin = types.SimpleNamespace(buffer=io.BytesIO(listing.encode()))
            with mock.patch.object(check.sys, "stdin", stdin), mock.patch.object(check, "file_sha", sha):
                return run("mounted", self.bundle, row, tree)

        self.assert_fails("mixed/ghost: no error, not EIO", ask())  # it vanished
        stand_in()
        code, out = ask()
        self.assertEqual(code, 0, out)
        self.assert_fails("mixed/ghost: EACCES, not EIO", ask(check.errno.EACCES))
        self.assert_fails("mixed/ghost: not a stand-in: it cannot be looked at, or can be read", ask(None))
        for wrong in ({"text": ""}, {"mode": 0o600}, {"mtime": 5}):
            stand_in(**wrong)
            self.assert_fails("mixed/ghost: not a stand-in: {", ask())
        os.remove(ghost)
        os.mkdir(ghost)
        self.assert_fails("mixed/ghost: not a stand-in", ask())

    def test_output_has_a_limit(self):
        self.lie({"command": "subvolumes", "out": [r"\Z", "x" * 4096]})
        with mock.patch.object(check, "MAX_FILE", 1024):
            self.assert_fails("crash: snapshots: subvolumes", self.check("--row", "snapshots"))


if __name__ == "__main__":
    unittest.main()
