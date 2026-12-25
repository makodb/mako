from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import session_methods as model
from mongo80.terms import DifferentFrom, Ref


class SessionMethods(unittest.TestCase):
    def test_explicit_implicit_foreign_and_released(self):
        items = contract.compile_plans(model.SUITE)
        self.assertEqual(items, list(model.histories()))
        tested = set()
        for p in items:
            with self.subTest(p.name):
                a, b = [s for s in p.steps if model.PAIR in s.rules]
                foreign, = [s for s in p.steps if model.FOREIGN in s.rules and s.command]
                released, = [s for s in p.steps if model.RELEASED in s.rules]
                api = a.request["api"]
                tested.add(api)
                self.assertTrue(a.request["useSession"])
                self.assertNotIn("useSession", b.request)
                self.assertEqual(api, b.request["api"])
                for step, kind in ((a, Ref), (b, DifferentFrom)):
                    cmd = step.expect.fields["events"][0]["command"]
                    self.assertIsInstance(cmd.fields["lsid"]["id"], kind)
                    self.assertIn("sessionId", cmd.absent)
                close, = [s for s in p.steps if s.request["api"] == "mongoc_client_session_destroy"]
                self.assertLess(p.steps.index(foreign), p.steps.index(close))
                self.assertLess(p.steps.index(close), p.steps.index(released))
                for step, slot in ((foreign, 1), (released, 0)):
                    self.assertEqual(step.request["api"], api)
                    self.assertEqual(step.request["opts"]["sessionId"], model.OPTION)
                    self.assertEqual(step.request.get("clientSlot", 0), slot)
                    self.assertEqual(step.expect.fields["events"], [])
                    self.assertIs(step.expect.fields["success"], False)
                self.assertEqual(p.steps[-1].command, "find")
        self.assertEqual(tested, {"mongoc_collection_" + method for method in model.CRUD})

    def test_bound_session_requires_a_registered_program(self):
        plan = next(model.histories())
        altered = replace(plan, steps=plan.steps[:-1])
        for p, port in ((altered, 29511), (plan, True), (plan, "localhost")):
            with self.assertRaisesRegex(ValueError, "invalid session method schedule"):
                driver.live_session_selector(None, port, p, {})
