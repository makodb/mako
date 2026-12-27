from copy import deepcopy
import unittest

import contract
import driver
import run
from mongo80 import retry_pool as model, server_faults


class PoolRetries(unittest.TestCase):
    def test_one_waiter_and_exactly_three_starts(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans("retry-pool"))
        for p in plans:
            self.assertEqual(run.selected("retry-pool", p.name), [server_faults.bootstrap(), p])
            (pair,) = (s for s in p.steps if "queuedCalls" in s.request)
            fields = pair.expect.fields
            self.assertEqual(len(pair.request["queuedCalls"]), 1)
            self.assertEqual(fields["checkoutStarts"], 1)
            self.assertEqual(len(fields["events"]), 2)
            self.assertTrue(fields["success"])
            later, = fields["queuedResults"]
            self.assertTrue(later.fields["success"])
            self.assertEqual(len(later.fields["events"]), 1)
            self.assertEqual("txnNumber" in fields["events"][0]["command"].fields, p.retry_writes)
            self.assertEqual(p.steps[6].request["command"]["data"]["blockTimeMS"], 1000)
            self.assertEqual(p.steps[-2].request["command"], server_faults.OFF)

    def test_only_registered_workers_may_use_the_private_pool(self):
        for plan in model.histories():
            uri = driver.connection_string(27027, plan, None)
            self.assertIn("maxPoolSize=1", uri)
            self.assertIn("retryWrites=" + str(plan.retry_writes).lower(), uri)
            self.assertIn("retryReads=" + str(plan.retry_reads).lower(), uri)
            changed = deepcopy(plan)
            waiter, = changed.steps[7].request["queuedCalls"]
            waiter["collection"] = "other"
            with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                driver.connection_string(27027, changed, None)
