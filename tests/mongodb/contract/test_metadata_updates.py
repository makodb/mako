from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import handshake_target
from mongo80 import metadata_updates as model
from mongo80.terms import Unsupported, Violation, check
import sources


class MetadataUpdatesTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("handshake_updates")
        cls.steps = {p.index: p.steps[0] for p in model.histories(cls.rows)}

    def test_exact_tables_and_setup(self):
        self.assertEqual(len(self.rows), 40)
        self.assertEqual(len(self.steps), 40)
        self.assertEqual([sum(r["test"] == n for r in self.rows) for n in range(1, 12)],
                         [4, 4, 7, 1, 1, 1, 3, 3, 1, 12, 3])
        self.assertEqual([(r["test"], r["case"]) for r in self.rows if r.get("struck")], [(7, 1), (8, 1)])
        self.assertEqual(model.VERSION, sources.ORIGINS["poolObserver"][0]["version"])
        self.assertEqual(self.steps[101].request["initial"], ["library", "1.2", "Library Platform"])
        self.assertIsNone(self.steps[201].request["initial"])
        self.assertEqual(self.steps[201].request["phases"][0], [self.steps[101].request["initial"]])
        self.assertEqual(self.steps[401].expect["application"][1:], [self.steps[401].expect["application"][1]] * 2)

    def test_alignment_and_identity(self):
        step = self.steps[1001]
        self.assertEqual(step.expect["application"][-1]["name"], "PyMongo||F2")
        self.assertEqual(step.expect["application"][-1]["version"], model.VERSION + "||")
        self.assertEqual(self.steps[1011].expect["application"][-1]["name"], "PyMongo|PyMongo")
        self.assertEqual(self.steps[1010].expect["application"][-1]["name"], "PyMongo|F1|F1")
        row = next(r for r in self.rows if r["test"] == 10 and r["case"] == 1)
        with self.assertRaises(Unsupported):
            model.program({**row, "expected": {"name": "PyMongo|F2"}})

    def test_duplicate_controls_and_delimiter_errors(self):
        wrappers = []
        for v in (None, "", "one", "two", "one"):
            self.assertTrue(model.append(wrappers, ["library", v, "P"]))
        self.assertEqual(len(wrappers), 3)
        for i in range(1, 4):
            step = self.steps[1100+i]
            self.assertEqual(step.expect["appends"], [[], [False]])
            self.assertEqual(step.expect["application"][-1]["name"], "PyMongo|library")
        self.assertEqual(self.steps[702].expect["application"][-1]["version"], model.VERSION + "|")

    def test_no_ping_reuse_or_byte_changes(self):
        hello = {"client": {"driver": {"name": model.NAME, "version": model.VERSION},
                            "platform": "platform"}, "clientBytes": 180, "unchanged": b"fixed"}
        with self.assertRaises(ValueError):
            handshake_target.application(SimpleNamespace(pings=[hello, hello]))
        actual = handshake_target.application(SimpleNamespace(pings=[hello, {**hello, "unchanged": b"changed"}]))
        self.assertFalse(actual[-1]["otherFieldsUnchanged"])
        expected = self.steps[901].expect
        valid = {"ping": [True], "backpressure": ["2", "2"], "appends": [[]], "application": actual[:1]}
        check(expected, valid, {})
        for changes in ({"backpressure": ["2", 2]}, {"application": actual[1:]}, {"ping": [False]}):
            with self.assertRaises(Violation):
                check(expected, {**valid, **changes}, {})

    def test_reject_mutated_setup_before_connecting(self):
        plan = model.program(self.rows[0])
        step, = plan.steps
        changed = replace(step, request={**step.request, "waitMS": 0})
        with patch("client_frames.observe") as start, self.assertRaises(ValueError):
            handshake_target.observe(12345, replace(plan, steps=(changed,)))
        start.assert_not_called()
