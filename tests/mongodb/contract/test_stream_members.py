from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import stream_members as model, voters
from mongo80.terms import Ref, Violation, check, resolve


class WatchSelection(unittest.TestCase):
    def test_roles_are_resolved_independently_but_each_cursor_stays_on_its_host(self):
        env = voters.bindings(["m1", "m2", "m3"], dict(primary=1, left=2, right=0))
        plan = model.history(True)

        def lookup(rule):
            step, = [s for s in plan.steps if rule in s.rules]
            return step

        def endpoint(pattern, address, server):
            shape = {key: pattern[key] for key in ("host", "server")}
            check(shape, {"host": address, "server": server}, env)

        first, = lookup(model.OPEN).expect.fields["events"]
        with self.assertRaises(Violation):
            endpoint(first, "m2", 7)
        endpoint(first, "m1", 7)
        self.assertEqual(resolve(lookup(model.KILL).request["opts"], env), {"serverId": 7})
        lost, cleanup, reopened, more = lookup(model.RESUME).expect.fields["events"]
        endpoint(lost, "m1", 7)
        with self.assertRaises(Violation):
            endpoint(cleanup.pattern, "m3", 9)
        with self.assertRaises(Violation):
            endpoint(reopened, "m2", 8)
        endpoint(reopened, "m3", 9)
        endpoint(more, "m3", 9)
        close, = lookup(model.CLOSE).expect.fields["events"]
        endpoint(close, "m3", 9)
        for member, server in (("m1", 9), ("m3", 7)):
            with self.assertRaises(Violation):
                endpoint(close, member, server)

    def test_target_requires_an_exact_registered_three_member_watch(self):
        for plan in model.histories():
            i, = [n for n, s in enumerate(plan.steps) if model.KILL in s.rules]
            action = plan.steps[i]
            self.assertEqual(action.request["opts"]["serverId"].name, "initialServer")
            other = replace(action, request={**action.request, "opts": {"serverId": Ref("primaryId")}})
            changed = replace(plan, steps=(*plan.steps[:i], other, *plan.steps[i+1:]))
            with self.assertRaisesRegex(ValueError, "watch server selection"):
                driver.live_watch_constraint(None, (22001, 22002, 22003), changed, {})
            with self.assertRaisesRegex(ValueError, "watch server selection"):
                contract.validate([changed], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "three distinct"):
                driver.connection_string((22002, 22002, 22003), plan, None)
