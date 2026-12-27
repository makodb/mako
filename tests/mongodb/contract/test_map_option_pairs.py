"""Counterexamples for the map-reduce option histories."""

from dataclasses import replace
import unittest

import contract
import ledger
import option_evidence
import run
from mongo80 import fields, map_option_pairs as cases, stable_client
from mongo80.terms import Binary, Code, Violation, check


class MapOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {p.name.removeprefix("map_type_"): p for p in cases.histories(driver=False)}
        plans = stable_client.ordinary(cases.histories(driver=True))
        cls.client = {p.name.removeprefix("driver-map_type_"): p for p in plans}

    def test_each_constrained_path_has_a_control_and_monitored_rejection(self):
        plans = list(self.raw.values())
        _, manual = ledger.options(plans)
        index = option_evidence.planned({"mapReduce": manual["mapReduce"]}, plans)
        self.assertEqual(index["totals"]["accepted"]["planned"], 15)
        self.assertEqual(index["totals"]["typePair"]["planned"], 14)
        self.assertEqual(self.raw.keys(), self.client.keys())
        for row in index["options"]:
            key = row["path"]
            self.assertEqual("typePair" in row, key != "comment")
            self.assertEqual("valuePair" in row, key in cases.INVALID)
            if "typePair" in row:
                bad = row["typePair"]["example"]["step"]
                self.assertEqual(self.raw[key].steps[bad-1].request[key], Binary(b"wrong"))
                self.assertFalse(self.client[key].steps[bad-1].expect.fields["success"])
                self.assertTrue(run.independent_tail(self.client[key], bad))

    def test_input_filter_limit_reduce_and_finalization(self):
        plan = self.raw["reduce"]
        invalid, execution, control = plan.steps[1:4]
        self.assertIs(type(execution.request["reduce"]), Code)
        self.assertIs(type(invalid.request["reduce"]), Binary)
        check(control.expect, {"ok": 1, "results": [{"_id": 3, "value": 31}, {"_id": 2, "value": 37}]}, {})
        for bad in (33, 41, 31):
            with self.assertRaises(Violation):
                check(control.expect, {"ok": 1, "results": [{"_id": 3, "value": 31}, {"_id": 2, "value": bad}]}, {})
        for error in ({"ok": 0}, {"ok": 0, "code": 0, "errmsg": "bad"}, {"ok": 1, "results": []}):
            with self.assertRaises(Violation):
                check(execution.expect, error, {})
        self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 2))

    def test_merge_rejects_mutation_and_requires_overwrite(self):
        before = [{"_id": 1, "value": 50}, {"_id": 9, "value": 12}]
        after = [{"_id": k, "value": v} for k, v in ((1, 3), (2, 11), (3, 9), (9, 12))]
        for key in cases.STORED:
            plan = self.raw[key]
            self.assertFalse(run.independent_tail(plan, 2))
            self.assertTrue(run.independent_tail(plan, 3))
            for i, data, wrong in ((3, before, after), (6, after, before)):
                batch = plan.steps[i].expect.fields["cursor"].fields["firstBatch"]
                check(batch, data, {})
                with self.assertRaises(Violation):
                    check(batch, wrong, {})
            self.assertEqual(plan.steps[4], plan.steps[7])

    def test_release_null_and_manual_javascript_restriction(self):
        plan = self.raw["null"]
        absent, null = plan.steps[1:3]
        self.assertNotIn("finalize", absent.request)
        self.assertIsNone(null.request["finalize"])
        self.assertEqual(null.expect, absent.expect)
        self.assertFalse(fields.compatible("javascript or string", None))
        self.assertTrue(fields.compatible("javascript or string or null", None))
        check(null.review.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})
        with self.assertRaises(Violation):
            check(null.review.expect, {"ok": 1}, {})
        call = self.client["null"].steps[2]
        self.assertTrue(contract.independent_review(call))
        self.assertFalse(contract.independent_review(replace(call, rules=("client.map_pair",))))
        event, = call.review.expect.fields["events"]
        self.assertIsNone(event["command"].fields["finalize"])
        actual = {"events": [{**event, "command": event["command"].fields}], "success": False,
                  "reply": {"ok": 0, "code": 14, "errmsg": "type"},
                  "error": {"domain": "server", "code": 14, "message": "type"}}
        check(call.review.expect, actual, {})
        actual["error"]["code"] = 9
        with self.assertRaises(Violation):
            check(call.review.expect, actual, {})

    def test_required_arguments_and_extra_properties(self):
        plan = self.raw["grammar"]
        first, second, third, extra, control = plan.steps[1:6]
        for key, step in zip(("map", "reduce", "out"), (first, second, third), strict=True):
            self.assertEqual(step.request, {k: v for k, v in control.request.items() if k != key})
        self.assertEqual(extra.request, {**control.request, "alloy": "extra"})
