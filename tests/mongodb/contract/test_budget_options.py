import unittest

import budget_target as target
from mongo80 import budget_options as model
from mongo80.terms import Violation, check


class BudgetOptions(unittest.TestCase):
    def test_four_distinct_effective_budgets(self):
        for i, level in enumerate(model.LEVELS):
            req = dict(model.trials())["inherit_" + level]
            step = model.history("inherit_" + level, req).steps[0]
            self.assertEqual(list(step.request["levels"]), list(model.LEVELS[:i+1]))
            result = {"commands": ["find"], "valid": True, "result": "ok"}
            for j, limit in enumerate(model.VALUES):
                sample = {**result, "maxTimeMS": [limit - 1]}
                if i == j:
                    check(step.expect, sample, {})
                else:
                    with self.assertRaises(Violation):
                        check(step.expect, sample, {})

    def test_invalid_operation_must_not_issue_find_and_zero_cannot_retain_finite_budget(self):
        cases = dict(model.trials())
        for key in model.LEVELS:
            bad = "negative_" + key
            step = model.history(bad, cases[bad]).steps[0]
            with self.assertRaises(Violation):
                check(step.expect, {"result": "client", "commands": ["find"]}, {})
            zero = "zero_" + key
            plan = model.history(zero, cases[zero])
            row = {"commands": ["find"], "valid": True, "maxTimeMS": [150], "faults": 1,
                   "result": "ok", "elapsedUS": 408000, "finite": False, "timerOverflow": False}
            with self.assertRaises(ValueError):
                target.validate(plan.steps[0], row, False)
            row["maxTimeMS"] = [None]
            target.validate(plan.steps[0], row, False)
            check(plan.steps[0].expect, row, {})

    def test_runtime_timer_is_not_a_server_error(self):
        plan = model.history("wide", dict(model.trials())["wide"])
        row = {"commands": ["find"], "valid": False, "maxTimeMS": [2147491839],
               "result": "timeout", "elapsedUS": 6100, "finite": True, "timerOverflow": True}
        rows = [{"history": plan.name, "sample": row}]
        verdict = [{"history": plan.name, "matched": True}]
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], verdict)
        row.update(result="server", timerOverflow=False, code=2)
        self.assertEqual(rows, target.summarize(rows, [plan], [], verdict))
        row["maxTimeMS"] = [3000]
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], verdict)

    def test_output_iteration_requires_absent_destination(self):
        for stage in ("merge", "out"):
            step = model.output(stage, "iteration").steps[0]
            with self.assertRaises(Violation):
                check(step.expect, {"result": "client", "commands": [], "stored": True}, {})
            with self.assertRaises(ValueError):
                target.observe((1234,), dict(step.request, pipeline=[]), object())
