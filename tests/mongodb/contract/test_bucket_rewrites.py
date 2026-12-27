from dataclasses import replace
import unittest

import contract
from mongo80 import bucket_rewrites as br
from mongo80.terms import Violation, check


class BucketRewrites(unittest.TestCase):
    def test_only_the_marked_operation_uses_the_shard(self):
        for plan in br.histories():
            self.assertEqual(plan.profile, br.replica.ROUTER)
            self.assertFalse(plan.steps[-1].on_member)
            self.assertEqual(plan.steps[-1].command, "find")
            for step in plan.steps:
                if "bucket.scope" in step.rules:
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "n": 1}, {})
                elif step.on_member and step.command != "hello":
                    request = step.request
                    if step.command == "bulkWrite":
                        request, = request["nsInfo"]
                        self.assertTrue(request["ns"].startswith("sensors.system.buckets."))
                    else:
                        self.assertTrue(request[step.command].startswith("system.buckets."))
                    if "declaration.bucket_flag" in step.rules:
                        from mongo80.declared_booleans import WRONG
                        self.assertIn(request[br.FLAG], WRONG)
                    elif "declaration.bucket_index" in step.rules:
                        from mongo80.terms import Binary
                        self.assertIsInstance(request[br.FLAG], Binary)
                    else:
                        self.assertIs(request[br.FLAG], True)

    def test_only_the_reviewed_rewrite_can_target_a_member(self):
        plan = br.write("insert")
        step = plan.steps[-2]
        altered = replace(step, request={**step.request, "insert": "system.buckets.different"})
        with self.assertRaisesRegex(ValueError, "config member request"):
            contract.validate([replace(plan, steps=(*plan.steps[:-2], altered, plan.steps[-1]))],
                              contract.rulebook())

    def test_partial_delete_keeps_a_sibling_measurement(self):
        plan = br.write("findAndModify")
        self.assertEqual(plan.steps[-2].expect.fields["value"], br.ROWS[-1])
        batch = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(batch, br.ROWS[:-1])
        with self.assertRaises(Violation):
            check(batch, [br.ROWS[1]], {})
