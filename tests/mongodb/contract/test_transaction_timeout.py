from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import client_commit, server_faults, transaction_timeout as deadline
from mongo80.terms import Long, Violation, check


class CallbackDeadline(unittest.TestCase):
    def test_three_independent_expirations(self):
        plans = contract.compile_plans("transaction-timeout")
        self.assertEqual(plans, deadline.histories())
        self.assertEqual(run.selected("transaction-timeout", None), [server_faults.bootstrap(), *plans])
        labels = (client_commit.TRANSIENT, client_commit.UNCERTAIN, client_commit.TRANSIENT)
        for i, (p, label) in enumerate(zip(plans, labels, strict=True)):
            install, off = [s.request["command"] for s in p.steps if s.request.get("failPointControl")]
            self.assertEqual(off, server_faults.OFF)
            self.assertEqual(install["mode"], {"times": 1})
            self.assertEqual(install["data"]["blockTimeMS"], 100)
            step, = (s for s in p.steps if s.request.get("shortTransactionLimit"))
            self.assertEqual(step.request["actions"], ["retry"] if i == 0 else ["return"])
            values = step.expect.fields
            self.assertEqual(values["limitMS"], Long(10))
            check(values["elapsedMS"], Long(10), {})
            with self.assertRaises(Violation):
                check(values["elapsedMS"], Long(9), {})
            self.assertEqual(values["attempts"], 1)
            self.assertIs(values["success"], False)
            self.assertEqual([e["name"] for e in values["events"]],
                             ["insert", "abortTransaction" if i == 0 else "commitTransaction"])
            if i:
                self.assertEqual(install["data"]["errorLabels"], [label])
                reply = {"ok": 0.0, "code": 251, "codeName": "NoSuchTransaction",
                         "errmsg": "unavailable", "errorLabels": [label]}
                self.assertEqual(values["attemptEvents"][-1]["failure"], values["reply"])
            else:
                reply = {"rejected": 1, "errorLabels": [label]}
            check(values["reply"], reply, {})
            for invalid in ([], [label, "Other"], ["RetryableWriteError"]):
                with self.assertRaises(Violation):
                    check(values["reply"], dict(reply, errorLabels=invalid), {})
            self.assertEqual(p.steps[-1].expect.fields["rows"], [])

    def test_only_reviewed_limit_can_reach_the_hook(self):
        p = deadline.histories()[0]
        steps = tuple(replace(s, request={**s.request, "shortTransactionLimit": 1})
                      if "shortTransactionLimit" in s.request else s for s in p.steps)
        with self.assertRaisesRegex(ValueError, "unreviewed transaction timeout"):
            driver.connection_string(27017, replace(p, steps=steps), None)
