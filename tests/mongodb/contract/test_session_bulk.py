from dataclasses import replace
import unittest

import contract
from mongo80 import collection_bulk, session_bulk as model, session_methods as methods
from mongo80.terms import Bind, DifferentFrom, Long, Ref


class SessionBulkTests(unittest.TestCase):
    def test_same_session_across_commands_and_setter_orders(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 3)
        for plan in plans:
            calls = [s.request["api"] for s in plan.steps]
            setter = collection_bulk.PREFIX + "set_client_session"
            if plan.name.endswith("constructor"):
                self.assertNotIn(setter, calls)
                create = plan.steps[calls.index(collection_bulk.CREATE)]
                self.assertEqual(create.request["opts"]["sessionId"], methods.OPTION)
            else:
                self.assertEqual(calls.count(setter), 1)
                before = calls.index(setter) < calls.index(collection_bulk.PREFIX + "set_client")
                self.assertEqual(before, plan.name.endswith("set_client"))
            explicit, implicit = [s for s in plan.steps if model.PAIR in s.rules]
            for dispatch in (explicit, implicit):
                events = dispatch.expect.fields["events"]
                self.assertEqual([e["name"] for e in events], ["insert", "update", "delete"])
                ids = [e["command"].fields["lsid"]["id"] for e in events]
                self.assertEqual(len({v.name for v in ids}), 1)
                if dispatch == implicit:
                    self.assertIsInstance(ids[0], Bind)
                    self.assertIsInstance(ids[0].kind, DifferentFrom)
                else:
                    self.assertIsInstance(ids[0], Ref)
                self.assertTrue(all("sessionId" in e["command"].absent for e in events))

    def test_invalid_option_survives_through_execution(self):
        plan = model.history("constructor")
        for slot in (1, 0):
            calls = [s for s in plan.steps if model.INVALID in s.rules and s.request.get("clientSlot", 0) == slot]
            self.assertEqual(len(calls), 6)
            for s in calls[1:4]:
                self.assertFalse(s.expect.fields["queued"])
            self.assertTrue(all(s.expect.fields["invalidArgument"] for s in calls[1:5]))
            self.assertEqual(calls[4].expect.fields["server"], Long(0))
            self.assertTrue(all(s.expect.fields["events"] == [] for s in calls))
        self.assertFalse(methods.approved(replace(plan, steps=plan.steps[:-1])))
