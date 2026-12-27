from dataclasses import replace
import unittest

import contract
from mongo80 import stream_positions as positions
from mongo80.terms import Long, Violation, check


class StreamPosition(unittest.TestCase):
    def test_tokens_change_with_the_consumer_not_the_fetch(self):
        for plan, batch_size in zip(positions.histories(), (3, 5), strict=True):
            read = plan.steps[5]
            event, = read.expect.fields["events"]
            self.assertEqual(event["command"].fields["batchSize"], Long(batch_size))
            batch, = read.expect.fields["batches"]
            self.assertEqual(batch["count"], 3)
            page = batch["postBatchResumeToken"]
            env = {page.name: {"page": 3}}
            for i in range(2):
                pattern = plan.steps[5 + 3*i].expect.fields["event"].fields["_id"]
                token = {"doc": i}
                check(pattern, token, env)
                getter = plan.steps[7 + 3*i]
                result = {"events": [], "success": True, "token": token}
                check(getter.expect, result, env)
                for bad in (env[page.name], {"doc": 1 - i}, None):
                    with self.assertRaises(Violation):
                        check(getter.expect, {**result, "token": bad}, env)
            for step in (plan.steps[8], plan.steps[11]):
                self.assertIsNone(step.command)
                self.assertEqual(step.expect.fields["events"], [])
            final = plan.steps[13]
            result = {"events": [], "success": True, "token": env[page.name]}
            check(final.expect, result, env)
            with self.assertRaises(Violation):
                check(final.expect, {**result, "token": {"doc": 1}}, env)

    def test_skip_or_reorder_a_cached_event(self):
        plan = next(positions.histories())
        altered = replace(plan, steps=plan.steps[:8] + plan.steps[11:])
        with self.assertRaisesRegex(ValueError, "change stream batch"):
            contract.validate([altered], contract.rulebook(), "client")
