from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import driver_model
from mongo80 import log_settings as model
from mongo80.terms import Long, Violation, check


class LogSettings(unittest.TestCase):
    def setUp(self):
        self.plans = {p.name.split("-")[-1]: p for p in model.histories()}

    def test_names_are_case_insensitive_and_failed_lookup_preserves_the_enum(self):
        steps = self.plans["names"].steps[1:-1]
        self.assertEqual(len(steps), 22)
        for s in steps:
            value = s.expect.fields["value"]
            good = {"returned": True, "events": [], "value": value, "success": s.expect.fields["success"]}
            check(s.expect, good, {})
            if not good["success"]:
                self.assertEqual(value, 5 if s.request["api"].endswith("level") else 3)
            with self.assertRaises(Violation):
                check(s.expect, {**good, "value": -1}, {})
        by_name = {s.request["name"]: s.expect.fields["value"] for s in steps}
        self.assertEqual(by_name["OFF"], 0)
        self.assertEqual(by_name["INFO"], by_name["INFORMATIONAL"])
        self.assertEqual(by_name["WARN"], by_name["WARNING"])
        self.assertEqual(by_name["SERVERSELECTION"], 2)

    def test_each_reload_observes_individual_levels_and_the_length(self):
        cases = {
            "empty": ([4, 4, 4, 4], 1000, False, True, [0, 0, 0, 0], 37),
            "zero": ([1, 1, 1, 1], 0, False, True, [1, 1, 1, 1], 0),
            "overrides": ([5, 6, 4, 0], 73, True, True, [5, 6, 4, 0], 73),
            "unlimited": ([4, 4, 4, 8], 2147479551, False, True, [0, 0, 0, 8], 2147479551),
            "bad_global": ([5, 6, 4, 0], 1000, False, False, [5, 6, 4, 0], 37),
            "bad_component": ([5, 6, 7, 0], 1000, False, False, [5, 6, 7, 0], 37),
            "maximum": ([3, 4, 4, 4], 2147479551, False, True, [3, 0, 0, 0], 2147479551),
            "oversize": ([4, 6, 4, 4], 1000, False, False, [4, 6, 4, 4], 37),
        }
        self.assertEqual(set(self.plans), {*cases, "names"})
        for name, (before, n, levels_ok, limit_ok, after, m) in cases.items():
            plan = self.plans[name]
            rows = [deepcopy(s.expect.fields) for s in plan.steps]
            self.assertEqual([r["level"] for r in rows if "level" in r], before + [0] * 4 + after)
            self.assertEqual([r["length"] for r in rows if "length" in r], [Long(n), Long(37), Long(m)])
            reloads = [i for i, s in enumerate(plan.steps) if s.request["api"].endswith("_from_env")]
            self.assertEqual([rows[i]["success"] for i in reloads], [levels_ok, limit_ok])
            with patch.object(driver, "invoke_log_settings", return_value=rows):
                driver_model.exercise_local(None, plan)
                for index in reloads:
                    rows[index]["success"] = not rows[index]["success"]
                    with self.assertRaises(Violation):
                        driver_model.exercise_local(None, plan)
                    rows[index]["success"] = not rows[index]["success"]

    def test_settings_are_scoped_to_the_registered_child_environment(self):
        parent = {"MONGODB_LOG_PATH": "/unused", "MONGODB_LOG_ALL": "error", "PATH": "/bin"}
        plan = self.plans["unlimited"]
        with patch.object(driver.build_driver, "env", return_value=parent), \
                patch.object(driver, "_invoke_direct") as invoke:
            driver.invoke_log_settings("bin", plan)
            self.assertEqual(invoke.call_args.kwargs["env"], {"PATH": "/bin", **dict(plan.environment)})
            self.assertEqual(parent["MONGODB_LOG_ALL"], "error")
            self.assertIn("MONGODB_LOG_PATH", parent)
            changed = deepcopy(plan)
            changed.steps[2].request["component"] = False
            for other in (replace(plan, environment=(("MONGODB_LOG_PATH", "/unused"),)),
                          replace(plan, environment=(("PATH", "/unused"),)), changed):
                with self.assertRaisesRegex(ValueError, "unregistered"):
                    driver.invoke_log_settings("bin", other)
            invoke.assert_called_once()
