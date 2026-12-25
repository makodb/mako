from dataclasses import replace
import unittest

import contract
from mongo80 import session_atomic as model, session_methods as methods
from mongo80.terms import DifferentFrom, Ref


class AtomicSessionTests(unittest.TestCase):
    def test_appended_session_and_images(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 3)
        for plan in plans:
            a, b = [s for s in plan.steps if model.PAIR in s.rules]
            self.assertTrue(a.request["useSession"])
            self.assertNotIn("useSession", b.request)
            for index, (step, kind) in enumerate(((a, Ref), (b, DifferentFrom)), 1):
                command = step.expect.fields["events"][0]["command"]
                self.assertIsInstance(command.fields["lsid"]["id"], kind)
                self.assertIn("sessionId", command.absent)
                self.assertEqual(command.fields["query"], {"_id": index})
                result = step.expect.fields["reply"].fields["value"]
                increment = int(step.request.get("new", False))
                self.assertEqual(result, {"_id": index, "value": 10 * index + increment})
            for s in plan.steps:
                if methods.RELEASED in s.rules or s.request.get("clientSlot") == 1 and s.command:
                    self.assertEqual(s.request["opts"]["sessionId"], methods.OPTION)
                    self.assertFalse(s.expect.fields["success"])
                    self.assertEqual(s.expect.fields["events"], [])
            self.assertTrue(methods.approved(plan))
            self.assertFalse(methods.approved(replace(plan, steps=plan.steps[:-1])))
