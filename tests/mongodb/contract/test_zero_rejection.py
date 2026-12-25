import unittest
from contextlib import redirect_stdout
from dataclasses import replace
from io import StringIO

import contract
import run
import wire
from mongo80 import arithmetic_plans as arithmetic, place_cases, stable_client
from mongo80.terms import Ref, Violation, check


class ZeroRejection(unittest.TestCase):
    def test_positive_control_and_eligible_failure_count(self):
        counts = []
        for generator in (place_cases.histories(), arithmetic.histories()):
            count = 0
            for plan in generator:
                for i, step in enumerate(plan.steps, 1):
                    comparison = step.review and step.review.rule == "modulus.rejection"
                    self.assertEqual(bool(comparison), "modulus.zero" in step.rules)
                    if not comparison:
                        continue
                    count += 1
                    if count == 1:
                        self.assertTrue(run.independent_tail(plan, i))
                    for code in (16610, 4848403, 999):
                        reply = {"ok": 0, "code": code, "errmsg": "zero"}
                        self.assertTrue(wire.comparison(step.review, reply))
                        if code == 999:
                            with self.assertRaises(Violation):
                                check(step.expect, reply, {})
                        else:
                            check(step.expect, reply, {})
                    for change in ({"code": 0}, {"code": 2.0}, {"errmsg": ""}, {"ok": 1},
                                   {"cursor": {}}, {"writeErrors": []}, {"writeConcernError": {}}):
                        self.assertFalse(wire.comparison(step.review, {**reply, **change}))
            counts.append(count)
        self.assertEqual(counts, [8, 144])

    def test_exact_code_failure_retained_with_separate_same_call_check(self):
        plan = next(stable_client.ordinary([arithmetic.monitored("zero")]))
        self.assertEqual(sum(bool(getattr(s, "review", None)) for s in plan.steps), 24)
        call = plan.steps[1]
        self.assertTrue(contract.independent_review(call))
        event, = call.expect.fields["events"]
        command = event["command"].fields
        actual = {"events": [{**event, "command": command}], "success": False,
                  "error": {"domain": "server", "code": 999, "message": "server"},
                  "reply": {"ok": 0, "code": 999, "errmsg": "zero"}}
        with self.assertRaises(Violation) as raised:
            check(call.expect, actual, {})
        report = run.empty_counts()
        with redirect_stdout(StringIO()):
            run.failed_call("mongodb", plan, 2, call, actual, report, raised.exception)
        self.assertEqual(len(report["failures"]), 1)
        self.assertTrue(report["failures"][0]["continued"])
        self.assertTrue(report["sourceReviews"][0]["matched"])
        for bad in ({"events": []}, {"success": True}, {"error": {**actual["error"], "code": 888}},
                    {"error": {**actual["error"], "domain": "client"}}):
            self.assertFalse(wire.comparison(call.review, {**actual, **bad}))
        fields = call.review.expect.fields
        error = replace(fields["error"], fields={**fields["error"].fields, "code": Ref("elsewhere")})
        changed = replace(call.review.expect, fields={**fields, "error": error})
        self.assertFalse(contract.independent_review(replace(call, review=replace(call.review, expect=changed))))
