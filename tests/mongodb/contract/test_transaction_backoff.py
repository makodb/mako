from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import server_faults, transaction_backoff as timing
from mongo80.terms import DurationDifference, Kind, Long, Ref, Violation, check


class BackoffPair(unittest.TestCase):
    def test_paired_schedules(self):
        plan = timing.pair()
        self.assertEqual(contract.compile_plans("transaction-backoff"), [plan])
        self.assertEqual(run.selected("transaction-backoff", None), [server_faults.bootstrap(), plan])
        cases = [s for s in plan.steps if timing.RULE in s.rules and s.command == "insert"]
        self.assertEqual([s.request["sessionJitter"] for s in cases], [0, 1])
        for i, step in enumerate(cases):
            values = step.expect.fields
            self.assertEqual(values["attempts"], 14)
            self.assertEqual(values["draws"], 13)
            self.assertEqual(len(values["events"]), 28)
            for j, event in enumerate(values["events"]):
                self.assertEqual(event["name"], "commitTransaction" if j % 2 else "insert")
                self.assertEqual(event["command"].fields["txnNumber"], 14 * i + 1 + j // 2)
            replies = values["attemptEvents"][1::2]
            self.assertEqual([x["failure"].fields["code"] for x in replies if x["phase"] == "failed"], [251] * 13)
            self.assertEqual(replies[-1]["phase"], "succeeded")
        changed = tuple(replace(s, request={**s.request, "sessionJitter": False}) if s == cases[0] else s
                        for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "transaction timing"):
            driver.connection_string(27017, replace(plan, steps=changed), None)

    def test_strict_window_uses_microseconds(self):
        delta = DurationDifference(Ref("zero", Kind.POSITIVE_INT64), 2300000, 500000)
        reference = {"zero": Long(6123)}
        for valid in (1800001, 2300000, 2799999):
            check(delta, Long(6123 + valid), reference)
        for wrong in (Long(6123 + 1800000), Long(6123 + 2800000), 6123 + 2300000, True, None):
            with self.assertRaises(Violation):
                check(delta, wrong, reference)

    def test_each_control_interval_needs_its_own_cleanup(self):
        plan = timing.pair()
        commands = [i for i, s in enumerate(plan.steps) if s.request.get("failPointControl")]
        self.assertEqual(len(commands), 4)
        replies = [{"success": True, "reply": {"ok": 1.0}} for _ in plan.steps]
        self.assertTrue(run.controls_disabled(plan, replies))
        for i in commands[1::2]:
            bad = [*replies]
            bad[i] = {"success": False}
            self.assertFalse(run.controls_disabled(plan, bad))
        changed = list(plan.steps)
        a, b = commands[1:3]
        changed[a], changed[b] = changed[b], changed[a]
        with self.assertRaisesRegex(ValueError, "cleanup"):
            run.controls_disabled(replace(plan, steps=tuple(changed)), replies)
        del changed[a]
        with self.assertRaisesRegex(ValueError, "incomplete"):
            run.controls_disabled(replace(plan, steps=tuple(changed)), replies[:-1])
