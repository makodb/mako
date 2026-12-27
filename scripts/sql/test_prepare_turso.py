#!/usr/bin/env python3
"""Source preparation must preserve edits and reject incomplete patch sets."""

import contextlib
import hashlib
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import prepare_turso


class PrepareTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="mako-turso-prepare-test-")
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name)
        self.source = root / "source"
        self.source.mkdir()
        self.dependency = root / "dependency"
        self.dependency.mkdir()
        self.git("init", "--quiet")
        for name in ("Cargo.lock", "LICENSE.md", "existing"):
            (self.source / name).write_text("original\n")
        self.git("add", ".")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                 "commit", "--quiet", "-m", "fixture")
        self.revision = self.git("rev-parse", "HEAD").strip()
        checksum = hashlib.sha256(b"original\n").hexdigest()
        (self.dependency / "pin.toml").write_text(
            f'repository = "unused"\nrevision = "{self.revision}"\n'
            f'cargo_lock_sha256 = "{checksum}"\nlicense_sha256 = "{checksum}"\n'
        )
        (self.source / "existing").write_text("patched\n")
        (self.source / "added").write_text("new\n")
        self.git("add", "--intent-to-add", "added")
        (self.dependency / "change.patch").write_text(self.git("diff"))
        self.git("reset", "--quiet", "--hard", self.revision)
        (self.dependency / "series").write_text("change.patch\n")

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.source), *args], text=True)

    def prepare(self, verify=False):
        argv = ["prepare_turso.py", "--source", str(self.source)]
        if verify:
            argv.append("--verify-only")
        with patch.object(prepare_turso, "DEPENDENCY", self.dependency), \
                patch.object(sys, "argv", argv), contextlib.redirect_stdout(io.StringIO()):
            prepare_turso.main()

    def test_apply_and_verify_includes_added_file(self):
        self.prepare()
        self.prepare(verify=True)
        self.prepare()
        self.assertEqual((self.source / "added").read_text(), "new\n")
        self.assertEqual((self.source / "existing").read_text(), "patched\n")
        self.assertEqual(self.git("diff", "--cached", "--name-only"), "")

    def test_verify_does_not_apply_missing_patch(self):
        with self.assertRaises(SystemExit):
            self.prepare(verify=True)
        self.assertEqual((self.source / "existing").read_text(), "original\n")

    def test_partial_patch_is_preserved_and_rejected(self):
        (self.source / "existing").write_text("patched\n")
        with self.assertRaises(SystemExit):
            self.prepare()
        self.assertEqual((self.source / "existing").read_text(), "patched\n")
        self.assertFalse((self.source / "added").exists())

    def test_added_file_drift_is_preserved_and_rejected(self):
        self.prepare()
        (self.source / "added").write_text("user edit\n")
        with self.assertRaises(SystemExit):
            self.prepare()
        self.assertEqual((self.source / "added").read_text(), "user edit\n")

    def test_untracked_file_is_preserved_and_rejected(self):
        (self.source / "other").write_text("user file\n")
        with self.assertRaises(SystemExit):
            self.prepare()
        self.assertEqual((self.source / "other").read_text(), "user file\n")

    def test_staged_edit_is_preserved_and_rejected(self):
        (self.source / "existing").write_text("staged\n")
        self.git("add", "existing")
        with self.assertRaises(SystemExit):
            self.prepare()
        self.assertEqual(self.git("show", ":existing"), "staged\n")


if __name__ == "__main__":
    unittest.main()
