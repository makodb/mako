from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import driver_model
from mongo80.terms import Violation


class DriverGroups(unittest.TestCase):
    def test_all_suites_are_disjoint_and_subsets_are_stable(self):
        groups = driver_model.select_suites("all")
        self.assertEqual(set(groups), {"local", *contract.LOCAL_SUITES, *contract.DRIVER_SUITES})
        names = [p.name for cases in groups.values() for _, p, _ in cases]
        self.assertEqual(len(names), len(set(names)))
        for key, cases in groups.items():
            self.assertEqual(driver_model.select_suites(key), {key: cases})
            case = cases[-1]
            self.assertEqual(driver_model.select_suites("all", case[1].name), {key: [case]})
        with self.assertRaises(ValueError):
            driver_model.select_suites("all", "not-a-program")

    def test_tampered_last_group_blocks_preparation(self):
        groups = driver_model.select_suites("all")
        final = groups[next(reversed(groups))]
        case, plan, replies = final[-1]
        final[-1] = (case, replace(plan, steps=plan.steps[:-1]), replies)
        with (patch.object(driver_model, "select_suites", return_value=groups),
              patch.object(driver_model.driver, "compile_adapter") as build,
              patch.object(driver_model, "exercise_local") as start):
            with self.assertRaisesRegex(ValueError, "review changed histories"):
                driver_model.run(SimpleNamespace(suite="all", case=None, offline=True))
            build.assert_not_called()
            start.assert_not_called()

    def test_each_verdict_has_its_own_hashes_and_failures(self):
        groups = {key: value[:1] for key, value in driver_model.select_suites("all").items()
                  if key in ("local", "count")}
        with (patch.object(driver_model, "select_suites", return_value=groups),
              patch.object(driver_model.driver, "compile_adapter") as build,
              patch.object(driver_model.targets, "binary_id", return_value="redacted"),
              patch.object(driver_model, "exercise_local", side_effect=Violation("test failure")),
              patch.object(driver_model, "exercise", return_value={"requests": 1}) as exercise,
              patch.object(driver_model.deployments, "record") as record, patch("builtins.print")):
            with self.assertRaises(SystemExit) as error:
                driver_model.run(SimpleNamespace(suite="all", case=None, offline=True))
            self.assertEqual(error.exception.code, 1)
            build.assert_called_once()
            exercise.assert_called_once()
            results = {args.args[0]["suite"]: args.args[0] for args in record.call_args_list}
            self.assertEqual(results["local"]["verdict"], "failed")
            self.assertEqual(results["count"]["verdict"], "passed")
            for key, report in results.items():
                self.assertEqual(list(report["historySHA256"]), [groups[key][0][1].name])
