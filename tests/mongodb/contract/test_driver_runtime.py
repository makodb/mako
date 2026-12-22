from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import driver_model
import run
import sources
from mongo80 import driver_runtime as model
from mongo80.terms import Long, Violation, check


class DriverRuntime(unittest.TestCase):
    def setUp(self):
        self.plan = model.program(sources.C_DRIVER["version"])

    def test_exact_version_and_comparison_precedence(self):
        self.assertEqual(self.plan.profile, "driver-local")
        steps = self.plan.steps
        self.assertEqual(steps[0].request, {"api": "mongoc_init"})
        self.assertEqual(steps[-1].request, {"api": "mongoc_cleanup"})
        for step in steps:
            self.assertIsNone(step.command)
            self.assertEqual(step.expect.fields["events"], [])
        values = [s.expect.fields["value"] for s in steps[1:-1]]
        self.assertEqual(values, ["2.6.1", 2, 6, 1, True, True, False, True, False, True, False])
        for step, value in zip(steps[1:-1], values, strict=True):
            self.assertIs(type(step.expect.fields["value"]), type(value))
        self.assertEqual(steps[9].request, {"api": "mongoc_check_version", "major": 2, "minor": 7, "micro": 1})
        self.assertEqual(len({s.request["api"] for s in steps}), 7)
        for text in ("2.6", "2.6.1-pre", "02.6.1", "2.6.-1", "0.0.2147483648"):
            with self.assertRaises(ValueError):
                model.program(text)
        for step in model.program("3.0.0").steps:
            self.assertTrue(all(n >= 0 for n in step.request.values() if type(n) is int))

    def test_wrong_order_or_types_never_reach_the_binary(self):
        steps = self.plan.steps
        with patch.object(driver, "_invoke_direct") as invoke:
            for changed in (steps[1:], steps[:-1], steps[:1] + steps, steps + steps[-1:], steps[::-1]):
                with self.assertRaisesRegex(ValueError, "unregistered"):
                    driver.invoke_runtime(None, replace(self.plan, steps=changed))
            changed = deepcopy(self.plan)
            changed.steps[5].request["micro"] = True
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver_model.exercise_local(None, changed)
            invoke.assert_not_called()

    def test_preflight_checks_manifest_before_execution_and_rejects_mismatches(self):
        with patch("contract_export.verify", side_effect=ValueError("stale")), \
                patch.object(driver, "invoke_runtime") as invoke:
            with self.assertRaisesRegex(ValueError, "stale"):
                run.verify_runtime(None)
            invoke.assert_not_called()
        good = [deepcopy(step.expect.fields) for step in self.plan.steps]
        with patch.object(driver, "invoke_runtime", return_value=good):
            proof = run.verify_runtime(None)
            self.assertEqual(proof["history"], self.plan.name)
            self.assertEqual(proof["libmongoc"], "2.6.1")
            self.assertEqual(proof["calls"], len(good))
            self.assertEqual(len(proof["historySHA256"]), 64)
            driver_model.exercise_local(None, self.plan)
        for index, bad in ((0, {"returned": False}), (1, {"value": "2.6.2"}), (2, {"value": Long(2)}),
                           (3, {"value": 5}), (4, {"value": True}), (5, {"value": False}),
                           (7, {"value": True}), (-1, {"events": [{"name": "hello"}]})):
            changed = deepcopy(good)
            changed[index].update(bad)
            with self.assertRaises(Violation):
                check(self.plan.steps[index].expect, changed[index], {})
            with patch.object(driver, "invoke_runtime", return_value=changed):
                with self.assertRaisesRegex(ValueError, "runtime precondition failed"):
                    run.verify_runtime(None)
                with self.assertRaises(Violation):
                    driver_model.exercise_local(None, self.plan)
