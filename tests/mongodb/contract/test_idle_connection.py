"""Check the separation of internal socket traffic and observable callbacks."""

from dataclasses import replace
import unittest

import driver_model
from mongo80 import idle_connection as model
from mongo80.terms import Unsupported, Violation, check


class Idle(unittest.TestCase):
    def test_intervals_and_outcomes(self):
        self.assertEqual(len({c.name for c in model.CASES}), 12)
        for case in model.CASES:
            plan, wire = case.compile()
            self.assertFalse(plan.retry_reads or plan.retry_writes)
            names = [event["name"] for event, _ in wire]
            self.assertEqual(names, ["find", "ping", "find"] if case.interval == 25 else ["find", "find"])
            self.assertEqual(case.parameters["idleMS"], 100)
            self.assertEqual(case.parameters["socketCheckIntervalMS"], case.interval)
            i = case.parameters["afterCall"]
            self.assertEqual([s.request["filter"]["_id"] for s in plan.steps[i - 1:i + 1]], [1, 2])
            if case.failure:
                self.assertEqual(case.reconnect()["after"], 2)
                if case.failure == "close":
                    self.assertIsNone(wire[1][1])
                else:
                    self.assertEqual(wire[1][1]["ok"], 0.0)
            else:
                self.assertIsNone(case.reconnect())
            if case.interval == 25:
                self.assertEqual(wire[1][0]["database"], "admin")
                with self.assertRaises(Violation):
                    check(wire[1][0]["command"], {"ping": 1, "lsid": {}}, {})
            step = plan.steps[i].expect
            if case.monitor:
                expected = ([model.changed("Standalone", "Unknown"), model.changed("Unknown", "Standalone")]
                            if case.failure else [])
                self.assertEqual(step.fields["discovery"], expected)
                wrong = expected[::-1] or [model.changed("Standalone", "Unknown")]
                with self.assertRaises(Violation):
                    check(step, {**step.fields, "discovery": wrong}, {})
            else:
                self.assertEqual(len(step.fields["events"]), 1)
                with self.assertRaises(Violation):
                    check(step.fields["events"], [], {})

    def test_registration(self):
        for args in ((True,), (-1,), (None, "error"), (25, "other"), (0, "close"), (25, None, 1)):
            with self.assertRaises(Unsupported):
                model.Case(*args)
        case = model.Case(25, "close")
        plan, wire = case.compile()
        for altered, script in ((replace(plan, retry_reads=True), wire), (plan, wire[:-1])):
            with self.assertRaisesRegex(Violation, "unregistered"):
                driver_model.idle_reads(None, 0, altered, case, script)
