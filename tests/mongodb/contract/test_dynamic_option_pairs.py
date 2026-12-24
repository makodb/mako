"""Manual placeholders use isolated values, never malformed BSON keys."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import dynamic_option_pairs as cases, fields, stable_client
from mongo80.terms import Violation, check


class DynamicOptionTests(unittest.TestCase):
    def test_only_the_two_reviewed_value_pairs(self):
        raw = list(cases.histories(driver=False))
        _, manual = ledger.options(raw)
        evidence = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, raw)
        self.assertEqual(evidence["totals"]["valuePair"]["planned"], 2)
        self.assertEqual(evidence["totals"]["typePair"]["planned"], 0)
        self.assertEqual(evidence["totals"]["invalidType"]["planned"], 0)
        for path, plan in zip((cases.PARAMETER, cases.FILTER), raw, strict=True):
            initial, bad, control = plan.steps
            self.assertTrue(cases.pair(path, control, bad))
            self.assertFalse(cases.pair(path, initial, bad))
            self.assertFalse(cases.pair(path, control, control))
            self.assertFalse(option_evidence.only_change(control.request, bad.request, path))
            for key, value in (("comment", 1), ("$db", "other"), ("logLevel", 1)):
                changed = replace(bad, request={**bad.request, key: value})
                self.assertFalse(cases.pair(path, control, changed))

    def test_hidden_shape_changes_and_marker_changes_do_not_count(self):
        initial, bad, control = cases.parameter().steps
        self.assertEqual(fields.values(bad.request, cases.PARAMETER), [cases.UNKNOWN])
        self.assertEqual(fields.values(control.request, cases.PARAMETER), ["logLevel"])
        self.assertEqual(initial.request["logLevel"], 0)
        self.assertEqual(control.request["logLevel"], bad.request[cases.UNKNOWN])
        self.assertEqual(initial.expect, control.expect)
        for marker in (0, True, 1.0):
            changed = replace(bad, request={**bad.request, cases.UNKNOWN: marker})
            self.assertFalse(cases.pair(cases.PARAMETER, control, changed))
        response = {"ok": 0, "code": 72, "errmsg": "no option found to get"}
        check(bad.expect, response, {})
        with self.assertRaises(Violation):
            check(bad.expect, {**response, "logLevel": 0}, {})
        _, invalid, valid = cases.selector().steps
        self.assertEqual(fields.values(invalid.request, cases.FILTER), [{"ns": {"$in": cases.NAMESPACE}}])
        self.assertEqual(fields.values(valid.request, cases.FILTER), [{"ns": {"$in": [cases.NAMESPACE]}}])
        with self.assertRaises(Violation):
            check(invalid.expect, {**response, "inprog": []}, {})

    def test_c_monitor_and_independent_tail(self):
        raw = list(cases.histories(driver=False))
        calls = list(stable_client.ordinary(cases.histories(driver=True)))
        for plan, client in zip(raw, calls, strict=True):
            for i, (s, c) in enumerate(zip(plan.steps, client.steps, strict=True), 1):
                self.assertEqual(run.independent_tail(plan, i), i == 2)
                self.assertEqual(run.independent_tail(client, i), i == 2)
                self.assertEqual(c.expect.fields["success"], i != 2)
                event, = c.expect.fields["events"]
                self.assertEqual(event["command"].fields, {k: v for k, v in s.request.items() if k != "$db"})
