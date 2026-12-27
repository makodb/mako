from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import pool_relay
import pool_target
from mongo80 import pool_prose as model, replica
from mongo80.terms import Violation, check


class PoolProse(unittest.TestCase):
    def test_three_private_members_in_either_form(self):
        programs = contract.compile_plans("pool-events")
        self.assertEqual([p for p in programs if p.suite == model.SUITE], model.histories())
        for uri in (True, False):
            p = model.options(uri)
            self.assertEqual(p.profile, replica.VOTERS)
            step, = p.steps
            self.assertEqual(step.request["mode"], "uri" if uri else "arguments")
            settings = {"maxPoolSize": 7, "minPoolSize": 1, "maxIdleTimeMS": 21000,
                        "maxConnecting": 3, "waitQueueTimeoutMS": 4500}
            pools = [{"member": i, "options": settings.copy()} for i in range(3)]
            result = {"client": settings, "pools": pools, "ping": True,
                      "checkout": ["started", {"out": 2}, {"in": 2}]}
            check(step.expect, result, {})
            for key in settings:
                bad = deepcopy(result)
                bad["pools"][1]["options"][key] += 1
                with self.assertRaises(Violation):
                    check(step.expect, bad, {})
            for bad in ({"pools": pools[:2]}, {"pools": [pools[0], pools[0], pools[2]]},
                        {"checkout": ["started", {"out": 2}, {"in": 3}]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**result, **bad}, {})

    def test_connection_error_only_after_attempt(self):
        p = model.setup_error()
        step, = p.steps
        schedule = pool_relay.Schedule(p)
        self.assertIsNone(schedule.next_fault())
        self.assertEqual(schedule.next_fault(), {"closeConnection": True})
        self.assertIsNone(schedule.next_fault())
        result = {"skipped": schedule.skipped, "applied": schedule.applied, "sent": False, "networkError": True,
                  "checkout": ["started", {"failed": "connectionError"}]}
        check(step.expect, result, {})
        for bad in ({"checkout": ["started", {"failed": "timeout"}]}, {"sent": True},
                    {"applied": 0}, {"skipped": 0}, {"networkError": False}):
            with self.assertRaises(Violation):
                check(step.expect, {**result, **bad}, {})
        wrong = replace(p, steps=(replace(step, request={**step.request, "skip": 0}),))
        with self.assertRaises(ValueError):
            pool_target.observe(1234, wrong)
        with self.assertRaises(ValueError):
            with pool_relay.relay(1234, wrong):
                self.fail("unregistered fault accepted")
