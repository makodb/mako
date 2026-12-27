from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import replica, stream_routed as model
from mongo80.terms import Bind, Long, Violation, check, resolve


class RoutedWatch(unittest.TestCase):
    def test_each_clean_empty_reply_requires_the_cached_token_and_next_continuation(self):
        plan = next(model.histories())
        step, = [s for s in plan.steps if model.PAGE in s.rules]
        token = {"_data": "first"}
        waiting = step.expect.fields["pendingBatches"]
        batch = waiting.member["batch"]
        reader = {"stream": Long(81), "reader": b"session"}
        pending = {**resolve(batch, reader), "postBatchResumeToken": token}
        continuation = waiting.member["continuation"]
        actual = {**continuation, "command": resolve(continuation["command"].fields, reader)}
        final = {**pending, "count": 3, "postBatchResumeToken": {"_data": "final"}}

        def project(previous, cached, command):
            result = {"events": [actual, command], "batches": [previous, final], "pendingTokens": [cached]}
            driver.routed_batches(result)
            self.assertEqual(result["events"], [actual])
            self.assertEqual(result["batches"], [final])
            return result["pendingBatches"]

        check(waiting, project(pending, token, actual), reader)
        for previous, cached, command in (
                ({**pending, "id": Long(82)}, token, actual),
                ({**pending, "count": 1}, token, actual),
                (pending, {"_data": "later"}, actual),
                (pending, token, {**actual, "command": {**actual["command"], "getMore": Long(83)}})):
            with self.assertRaises(Violation):
                check(waiting, project(previous, cached, command), reader)
        with self.assertRaisesRegex(ValueError, "unmatched"):
            driver.routed_batches({"events": [actual], "batches": [pending], "pendingTokens": [token]})

    def test_only_registered_router_programs_can_use_the_bounded_iteration(self):
        plans = list(model.histories())
        self.assertEqual(len(plans), 6)
        self.assertTrue(all(p.profile == replica.ROUTER for p in plans))
        self.assertTrue(all("initial_" not in p.name for p in plans))
        for plan in plans:
            changed = replace(plan, profile="replica")
            with self.assertRaisesRegex(ValueError, "routed change stream"):
                driver.live_watch_constraint(None, 22051, changed, {})
            with self.assertRaisesRegex(ValueError, "routed change stream"):
                contract.validate([changed], contract.rulebook(), "client")
            for step in plan.steps:
                if model.EXPIRED in step.rules:
                    event = step.expect.fields["events"][-1]
                    self.assertIsInstance(event["command"].fields["getMore"], Bind)
