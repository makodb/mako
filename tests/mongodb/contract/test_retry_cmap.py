from copy import deepcopy
from pathlib import Path
import unittest

import contract
import run
import rust_observer
from mongo80 import driver_helpers as model, retry_pool, server_faults
from mongo80.terms import Violation, check


class CmapRetry(unittest.TestCase):
    def test_workers_use_the_same_public_faults_and_distinct_processes(self):
        plans = [model.pool_retry(True), model.pool_retry(False)]
        self.assertEqual(plans, contract.compile_plans("retry-cmap"))
        groups = list(run.deployments(run.selected("retry-cmap", None)))
        self.assertEqual(groups, [(server_faults.PROFILE, [server_faults.bootstrap(), p]) for p in plans])
        for p, native in zip(plans, retry_pool.histories(), strict=True):
            step, = p.steps
            self.assertEqual(step.request["install"], native.steps[6].request["command"])
            self.assertEqual(step.request["options"]["maxPoolSize"], 1)
            self.assertEqual(len(step.expect["operation"]["events"]), 6)
            self.assertEqual(len(step.expect["operation"]["workers"]), 2)

    def test_only_complete_ordered_checkout_evidence_matches(self):
        expected = model.pool_retry(False).steps[0].expect["operation"]["cmap"]
        trace = ["checkedOut", "cleared", "failedConnection", "checkedOut", "checkedOut"]
        check(expected, trace, {})
        for changed in (trace[:-1], trace[1:], trace + ["cleared"],
                        [trace[0], trace[2], trace[1], *trace[3:]], [*trace[:2], "failedOther", *trace[3:]]):
            with self.assertRaises(Violation):
                check(expected, changed, {})

    def test_reject_extra_workers_before_invoking_external_binary(self):
        request = deepcopy(model.pool_retry(True).steps[0].request)
        request["arguments"]["workers"].append({})
        with self.assertRaisesRegex(ValueError, "invalid retry pool workers"):
            rust_observer.invoke(Path("unused"), 27027, request)
