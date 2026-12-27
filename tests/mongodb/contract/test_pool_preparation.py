"""Check the setup barrier, the deadline and isolation of setup records."""

import time
import unittest

from mongo80 import pool_preparation as model
from mongo80.terms import Unsupported, Violation, check
import preparation_target as target


class Preparation(unittest.TestCase):
    def setUp(self):
        self.plan = model.history("routers")
        self.step, = self.plan.steps
        self.window = target.Window((11, 12), self.step.request["client"])
        self.window.start = time.monotonic_ns()

    def test_all_data_bearing_pools_are_needed(self):
        w = self.window
        for port in w.ports:
            w.record("sdam", "hello", port, True)
            w.record("cmap", "ready", port, 1)
            w.record("cmap", "ready", port, 1)
        w.record("cmap", "ready", 11, 2)
        self.assertFalse(w.populated())
        w.record("cmap", "ready", 12, 2)
        self.assertTrue(w.populated())
        w.record("cmap", "close", 11, 1)
        self.assertFalse(w.populated())
        w.record("cmap", "ready", 11, 3)
        w.record("cmap", "clear", 12)
        self.assertFalse(w.populated())

    def test_unrelated_addresses_and_arbiter(self):
        w = self.window
        w.record("sdam", "hello", 13, True)
        w.record("sdam", "hello", 11, True)
        w.record("cmap", "ready", 11, 1)
        w.record("cmap", "ready", 11, 2)
        self.assertFalse(w.populated())
        w.record("sdam", "hello", 12, False)
        self.assertTrue(w.populated())

    def test_no_setup_leaks(self):
        w = self.window
        for port in w.ports:
            w.record("sdam", "hello", port, True)
            for key in ("connections", "topology"):
                w.record(key, "log", port)
            for i in range(2):
                w.record("cmap", "ready", port, i)
        self.assertEqual(w.visible, [])
        self.assertEqual(w.prepare(), "ready")
        w.record("cmap", "start", 11)
        self.assertEqual([row[2] for row in w.visible], ["start"])
        self.assertEqual(w.ignored, set(target.CHANNELS))

    def test_deadline_fails_without_test_command(self):
        self.window.start -= 7000000000
        with self.assertRaises(TimeoutError):
            self.window.prepare()
        self.assertIsNone(self.window.end)

    def test_omitted_or_zero_skip_wait(self):
        for mode in ("omitted", "zero"):
            plan = model.history(mode)
            w = target.Window((11,), plan.steps[0].request["client"])
            w.start = time.monotonic_ns()
            w.record("cmap", "pool", 11)
            self.assertEqual(w.prepare(), "skipped")
            self.assertEqual(w.end, w.start)
            self.assertFalse(w.ignored)
            self.assertEqual(len(w.visible), 1)

    def test_snapshot_review(self):
        sample = {"result": "ready", "success": True, "held": False, "pings": 1, "waitedUS": 1500000,
                  "earlyPings": 0, "setupLeaks": 0, "checkout": ["start", "out", "in"],
                  "ready": [2, 2], "discovered": [True] * 2, "ignored": dict.fromkeys(target.CHANNELS, True)}
        row = {"history": self.plan.name, "sample": sample}
        target.summarize([row], [self.plan], [(self.plan.name, 0, None)])
        for patch in ({"waitedUS": 6000001}, {"ready": [2, 1]}, {"setupLeaks": 1}):
            with self.assertRaises(Violation):
                check(self.step.expect, dict(sample, **patch), {})
        for patch in ({"waitedUS": True}, {"ready": [2]}, {"ignored": {}}, {"discovered": [1, 1]}):
            with self.assertRaises(ValueError):
                target.validate(self.step, dict(sample, **patch), False)
        with self.assertRaises(Unsupported):
            model.history("other")
