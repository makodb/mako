from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import session_checkout as model
from mongo80.terms import Binary, Violation, check


class SessionCheckout(unittest.TestCase):
    def test_one_client_with_retryable_writes(self):
        plan, = contract.compile_plans(model.SUITE)
        self.assertEqual(plan, model.history())
        self.assertTrue(plan.retry_writes)
        self.assertEqual(plan.profile, "replica")
        self.assertEqual(plan.steps[-3].request["size"], 1)
        trial = plan.steps[-2]
        self.assertEqual(len(trial.request["workers"]), 8)
        self.assertEqual(trial.request["sessionTrials"], 5)
        self.assertEqual(len(trial.expect.fields["rounds"]), 5)
        for row in trial.expect.fields["rounds"]:
            self.assertEqual(len(row), 8)
            for worker in row:
                with self.assertRaises(Violation):
                    check(worker, {"events": [], "success": True}, {})
        with self.assertRaisesRegex(ValueError, "invalid pooled session"):
            contract.check_pool_settings(replace(plan, retry_writes=False))

    def test_thresholds_use_every_trial(self):
        pattern = model.history().steps[-2].expect.fields["counts"]
        for numbers in ((7, 6, 3, 2, 1), (1, 1, 1, 1, 1)):
            check(pattern, [{"distinct": v} for v in numbers], {})
        for numbers in ((2, 2, 2, 2, 2), (1, 2, 1, 8, 7), (0, 1, 1, 1, 1), (1, 1, 1, 1)):
            with self.assertRaises(Violation):
                check(pattern, [{"distinct": v} for v in numbers], {})

    def test_count_from_uuid_bytes_per_round(self):
        def job(n, subtype=4):
            uid = Binary(bytes(6) + b"\x40\x01\x80" + bytes(6) + bytes([n]), subtype)
            return {"events": [{"command": {"lsid": {"id": uid}}}]}

        rounds = [[job(1), job(1), job(1, 3)], [job(1), job(2)], [job(3, 0)]]
        self.assertEqual(driver.session_counts(rounds), [{"distinct": 1}, {"distinct": 2}, {"distinct": 0}])
