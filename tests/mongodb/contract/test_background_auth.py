from dataclasses import replace
import unittest

import background_auth_target as target
import contract
from mongo80 import background_auth as monitor
from mongo80.terms import Violation, check


class BackgroundAuthentication(unittest.TestCase):
    def test_pre_operation_sample_follows_two_successful_polls(self):
        self.assertTrue(contract.native_required(monitor.histories()))
        for index, plan in enumerate(monitor.histories()):
            step, = plan.steps
            calls = step.request["calls"]
            self.assertEqual(calls[4]["api"], "mongoc_client_pool_push")
            self.assertEqual((calls[4]["waitFor"], calls[4]["count"]), ("succeeded", 2))
            self.assertEqual(calls[5]["api"], "mongoc_client_pool_pop")
            self.assertEqual(calls[6]["command"], {"dbStats": 1})
            self.assertEqual(calls[7]["count"], 3)
            self.assertFalse(any("password" in req or "username" in req for req in calls))
            self.assertTrue(monitor.pooled(monitor.client(index)))
            self.assertTrue(monitor.registered(plan))

    def test_monitor_and_application_counters_are_disjoint(self):
        for plan in monitor.histories():
            step, = plan.steps
            active = step.expect["operation"]
            self.assertEqual(sum(active["attempts"].values()), 1)
            self.assertEqual(active["speculative"], active["authenticated"])
            self.assertEqual(active["discovery"], int(step.request["explicit"] is None))
            for key in ("beforeOperation", "afterOperation"):
                baseline = step.expect[key]
                with self.assertRaises(Violation):
                    check(baseline, active, {})
                with self.assertRaises(Violation):
                    check(baseline, {**baseline, "discovery": 1}, {})
                for field in ("attempts", "speculative", "authenticated"):
                    with self.assertRaises(Violation):
                        check(baseline, {**baseline, field: active[field]}, {})

    def test_changed_workflow_is_rejected_before_fixture_creation(self):
        plan = monitor.history(0)
        step, = plan.steps
        bad = replace(step, request={**step.request, "calls": step.request["calls"][1:]})
        with self.assertRaisesRegex(ValueError, "private authenticated"):
            target.observe(None, replace(plan, steps=(bad,)), None)
        pool = monitor.client(0)
        self.assertFalse(monitor.pooled(replace(pool, steps=pool.steps[:-1])))
