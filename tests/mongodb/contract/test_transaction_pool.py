from copy import deepcopy
from pathlib import Path
import unittest

import contract
import run
import rust_observer
from mongo80 import driver_helpers as model, server_faults
from mongo80.terms import Violation, check


class WaitingTransaction(unittest.TestCase):
    def test_isolated_clears(self):
        plans = [model.queued_read(True), model.queued_read(False)]
        self.assertEqual(plans, contract.compile_plans("transaction-pool"))
        groups = list(run.deployments(run.selected("transaction-pool", None)))
        self.assertEqual(groups, [(server_faults.PROFILE, [server_faults.bootstrap(), p]) for p in plans])
        for active, plan in zip([True, False], plans, strict=True):
            step, = plan.steps
            self.assertIs(step.request["arguments"]["inTransaction"], active)
            self.assertEqual(step.request["options"], {"maxPoolSize": 1, "retryReads": False})
            self.assertEqual(step.request["install"], model.pool_retry(True).steps[0].request["install"])

    def test_failed_checkout_and_transaction_label(self):
        label = ["TransientTransactionError"]
        code = {"domain": "server", "code": 91, "labels": []}
        for active in (True, False):
            result = model.queued_read(active).steps[0].expect["operation"]
            error = {"domain": "poolCleared", "labels": label if active else []}
            holder = {"success": False, "error": code}
            waiting = {"success": False, "error": error}
            start = {"phase": "started", "commandName": "find", "requestId": 10}
            events = [start, dict(start, phase="failed", error=code)]
            cmap = ["checkoutStarted", "checkedOut", "checkoutStarted", "cleared", "failedConnection"]
            observation = {"workers": [holder, waiting], "events": events, "cmap": cmap}
            check(result, observation, {})
            for invalid in (dict(error, domain="other"), dict(error, labels=[] if active else label)):
                with self.assertRaises(Violation):
                    check(result, dict(observation, workers=[holder, dict(waiting, error=invalid)]), {})
            for invalid in (dict(observation, events=events + [start]), dict(observation, cmap=cmap[:-1]),
                            dict(observation, cmap=[*cmap[:2], cmap[3], cmap[2], cmap[4]])):
                with self.assertRaises(Violation):
                    check(result, invalid, {})

    def test_invalid_operation_never_dispatched(self):
        for field, key, value in (("options", "maxPoolSize", True), ("options", "retryReads", 0),
                                  ("arguments", "waiting", "invalid"), ("arguments", "inTransaction", 1)):
            req = deepcopy(model.queued_read(True).steps[0].request)
            req[field][key] = value
            with self.assertRaisesRegex(ValueError, "invalid waiting read"):
                rust_observer.invoke(Path("unused"), 27017, req)
