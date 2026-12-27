"""Keep diagnostic wording separate from dispatch and transaction state."""

from collections import Counter
from dataclasses import replace
import unittest

import run
from mongo80 import transaction_rejections as model
from mongo80.client import ComparedCall
from mongo80.terms import Unsupported, Violation, check


class Rejections(unittest.TestCase):
    def test_local_matrix(self):
        counts = Counter()
        for plan in model.histories():
            compared = [(i, s) for i, s in enumerate(plan.steps) if type(s) is ComparedCall]
            if not compared:
                self.assertTrue(any(model.PRIMARY in s.rules for s in plan.steps))
                counts[model.PRIMARY] += 1
                continue
            (i, step), = compared
            rule, = step.rules
            counts[rule] += 1
            self.assertEqual(step.review.rule, rule + "_261")
            self.assertEqual([s.expect for s in plan.steps[i - 2:i]], [s.expect for s in plan.steps[i + 1:i + 3]])
            self.assertTrue(all(model.PRESERVE in s.rules for s in plan.steps[i + 1:i + 3]))
            for j, message in enumerate(model.MESSAGES[rule]):
                data = {"success": False, "error": {"message": message, "invalidState": rule == model.ZERO}, "events": []}
                expectations = [step.expect, step.review.expect]
                check(expectations[j], data, {})
                with self.assertRaises(Violation):
                    check(expectations[1 - j], data, {})
                with self.assertRaises(Violation):
                    check(expectations[j], {**data, "events": [{"name": "find"}]}, {})
        self.assertEqual(counts, {model.READ: 6, model.WRITE: 4, model.PREF: 12, model.ZERO: 1, model.PRIMARY: 6})

    def test_only_local_failure_can_continue(self):
        for plan in model.histories():
            for index, step in enumerate(plan.steps, 1):
                self.assertEqual(run.independent_tail(plan, index), type(step) is ComparedCall)
                if type(step) is ComparedCall:
                    wrong = replace(plan, steps=plan.steps[:-1])
                    self.assertFalse(run.independent_tail(wrong, index))
                    steps = list(plan.steps)
                    steps[index - 1] = replace(step, request={**step.request, "useSession": False})
                    self.assertFalse(run.independent_tail(replace(plan, steps=tuple(steps)), index))

    def test_first_statement_and_final_state(self):
        for plan in model.histories():
            if plan.name.endswith("_unack"):
                continue
            decisions = [s.command for s in plan.steps if s.command in ("commitTransaction", "abortTransaction")]
            commit = plan.name.endswith("_running")
            self.assertEqual(decisions, ["commitTransaction" if commit else "abortTransaction"])
            after = plan.steps[-2].expect.fields["rows"]
            self.assertEqual([r["_id"] for r in after], [1, 2, 3] if commit else [1])
            events = [e["command"] for s in plan.steps for e in s.expect.fields["events"]]
            self.assertEqual(sum(e.fields.get("startTransaction", False) for e in events), 1)

    def test_invalid_combination(self):
        for args in (("find", None, True), ("insert_one", "primary", False), ("find_with_opts", None, 1)):
            with self.assertRaises(Unsupported):
                model.program(*args)
