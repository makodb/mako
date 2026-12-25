from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import session_commands as model, session_methods as methods
from mongo80.terms import DifferentFrom, Ref


class SessionCommands(unittest.TestCase):
    def test_three_owners_four_entry_points_each(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 15)
        apis = set()
        outputs = 0
        for plan in plans:
            apps = [s for s in plan.steps if s.request.get("methodCommand")]
            a, b, foreign, ended = apps
            self.assertEqual(len({s.request["api"] for s in apps}), 1)
            apis.add(a.request["api"])
            self.assertEqual(a.request["opts"], {"sessionId": methods.OPTION})
            self.assertNotIn("opts", b.request)
            for step, kind in ((a, Ref), (b, DifferentFrom)):
                cmd = step.expect.fields["events"][0]["command"]
                self.assertIsInstance(cmd.fields["lsid"]["id"], kind)
                self.assertIn("sessionId", cmd.absent)
            for step, rule, slot in ((foreign, methods.FOREIGN, 1), (ended, methods.RELEASED, 0)):
                self.assertEqual(step.request["opts"], a.request["opts"])
                self.assertEqual(step.request.get("clientSlot", 0), slot)
                self.assertIn(rule, step.rules)
                self.assertIs(step.expect.fields["success"], False)
                self.assertEqual(step.expect.fields["events"], [])
            if a.command == "aggregate":
                written = [s.request["command"]["pipeline"][0]["$out"] for s in (a, b)]
                self.assertEqual(written, [s.request["collection"] for s in plan.steps[-2:]])
                outputs += len(written)
        self.assertEqual(len(apis), 12)
        self.assertEqual(outputs, 6)

    def test_foreign_identifier_cannot_be_a_literal(self):
        plan = next(model.histories())
        steps = tuple(replace(s, request={**s.request, "opts": {"sessionId": 1}})
                      if methods.FOREIGN in s.rules and s.command else s for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "invalid session method schedule"):
            driver.live_session_selector(None, 21199, replace(plan, steps=steps), {})
