import unittest

import contract
from mongo80 import session_catalog as model, session_methods as methods
from mongo80.terms import DifferentFrom, Ref


class SessionCatalog(unittest.TestCase):
    def test_each_helper_preserves_ownership(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 7)
        for plan in plans:
            a, b = [s for s in plan.steps if model.PAIR in s.rules]
            self.assertTrue(methods.selected(plan) and methods.approved(plan))
            self.assertEqual(a.request["opts"]["sessionId"], methods.OPTION)
            self.assertNotIn("sessionId", b.request["opts"])
            for call, kind in ((a, Ref), (b, DifferentFrom)):
                event, = call.expect.fields["events"]
                self.assertIsInstance(event["command"].fields["lsid"]["id"], kind)
            foreign, expired = [s for s in plan.steps if s.command and
                                {methods.FOREIGN, methods.RELEASED}.intersection(s.rules)]
            for rejected in (foreign, expired):
                self.assertEqual(rejected.request["opts"], a.request["opts"])
                self.assertEqual(rejected.request["api"], a.request["api"])
                self.assertEqual(rejected.expect.fields["events"], [])
            if a.command in ("listIndexes", "createIndexes", "dropIndexes"):
                self.assertEqual(plan.steps[-2].command, "listIndexes")
            self.assertEqual(plan.steps[-1].command, "find")
