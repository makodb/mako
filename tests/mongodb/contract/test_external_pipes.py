import os
from dataclasses import replace
from pathlib import Path
import select
import stat
import tempfile
from types import SimpleNamespace
import unittest

import bsoncodec
import contract
import pipe_target
from mongo80 import external_pipes as pipes


class ExternalPipes(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.data = Path(temp.name)
        self.deployment = SimpleNamespace(data=self.data, profile=pipes.PROFILE)
        self.root = self.data / "external"
        self.assertEqual(pipe_target.arguments(self.data), [
            "--setParameter", "enableComputeMode=true", "--setParameter", "externalPipeDir=" + str(self.root) + "/"])
        self.plan = pipes.stream("order", [], pipes.ROWS)
        self.step, = self.plan.steps

    def test_feed_boundaries_and_cleanup(self):
        with pipe_target.feeds(self.deployment, self.step):
            for name, rows in self.step.feeds:
                path = self.root / name
                self.assertTrue(stat.S_ISFIFO(path.stat().st_mode))
                fd = os.open(path, os.O_NONBLOCK | os.O_RDONLY)
                with os.fdopen(fd, "rb", buffering=0) as stream:
                    self.assertTrue(select.select([fd], [], [], 4)[0])
                    self.assertEqual(stream.read(4096), b"".join(bsoncodec.encode(r) for r in rows))
                    self.assertTrue(select.select([fd], [], [], 4)[0])
                    self.assertEqual(stream.read(1), b"")
        self.assertEqual(list(self.root.iterdir()), [])

    def test_failure_before_reader_open_and_existing_files(self):
        with self.assertRaisesRegex(RuntimeError, "no reader"):
            with pipe_target.feeds(self.deployment, self.step):
                raise RuntimeError("no reader")
        preserved = self.root / pipes.SECOND
        preserved.write_bytes(b"existing")
        with self.assertRaises(FileExistsError):
            with pipe_target.feeds(self.deployment, self.step):
                self.fail("must reject occupied path")
        self.assertEqual(list(self.root.iterdir()), [preserved])
        self.assertEqual(preserved.read_bytes(), b"existing")

    def test_only_declared_feeds_and_profiles(self):
        bad = replace(self.step, feeds=(("unknown", pipes.LEFT),))
        with self.assertRaisesRegex(ValueError, "external input fixture"):
            with pipe_target.feeds(self.deployment, bad):
                self.fail("unexpected feed")
        for plan in (replace(self.plan, steps=(bad,)), replace(self.plan, profile="standalone")):
            with self.assertRaisesRegex(ValueError, "external data source"):
                contract.validate([plan], contract.rulebook())
        self.assertEqual(list(self.root.iterdir()), [])
