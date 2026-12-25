from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import session_methods as methods, session_namespaces as model
from mongo80.terms import DifferentFrom, Ref


class SessionNamespaces(unittest.TestCase):
    def test_lifecycle_pairs_and_verified_names(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 4)
        for plan in plans:
            a, b = [s for s in plan.steps if model.PAIR in s.rules]
            self.assertEqual(a.request["opts"]["sessionId"], methods.OPTION)
            self.assertNotIn("sessionId", b.request.get("opts", {}))
            for item, kind in ((a, Ref), (b, DifferentFrom)):
                starts = item.expect.fields["events"]
                self.assertIsInstance(starts[0]["command"].fields["lsid"]["id"], kind)
                if item.command == "renameCollection":
                    self.assertEqual([e["name"] for e in starts], ["renameCollection", "find"])
                    self.assertEqual(starts[1]["command"].fields["find"], item.request["newName"])
            released = next(i for i, step in enumerate(plan.steps) if methods.RELEASED in step.rules)
            after = plan.steps[released + 1:]
            self.assertEqual(len(after), 4 if a.command == "renameCollection" else 2)
            for call in after:
                self.assertIn(model.FIXTURE, call.rules)
                self.assertTrue(call.request["opts"]["nameOnly"])

    def test_only_the_two_disposable_databases(self):
        plan = model.history(model.REMOVE)
        self.assertEqual({s.request["database"] for s in plan.steps if s.command == "dropDatabase"},
                         set(model.DATABASES))
        steps = tuple(replace(step, request={**step.request, "database": "contract"})
                      if step.command == "dropDatabase" else step for step in plan.steps)
        with self.assertRaisesRegex(ValueError, "invalid session method schedule"):
            driver.live_session_selector(None, 27121, replace(plan, steps=steps), {})
