from dataclasses import replace
import unittest

import contract
from mongo80 import grid_retries, session_gridfs as model, session_methods as methods
from mongo80.terms import DifferentFrom, Ref


class GridFSSessions(unittest.TestCase):
    def test_distinct_files_and_unregistered_options(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 2)
        for plan in plans:
            opens = [s for s in plan.steps if s.request["api"] == "mongoc_client_get_gridfs"]
            self.assertEqual([s.request.get("clientSlot", 0) for s in opens], [0, 1])
            self.assertEqual([e["name"] for e in opens[1].expect.fields["events"]], ["listIndexes"] * 2)
            calls = [s for s in plan.steps if s.request.get("sessionLookup")]
            self.assertEqual(len(calls), 4)
            for index, kind in enumerate((Ref, DifferentFrom)):
                call = calls[index]
                self.assertIn(model.PAIR, call.rules)
                self.assertEqual(call.expect.fields["id"], grid_retries.FILES[index][0].id)
                cmd = call.expect.fields["events"][0]["command"]
                self.assertEqual("limit" in cmd.fields, "find_one" in call.request["api"])
                self.assertIsInstance(cmd.fields["lsid"]["id"], kind)
                self.assertIn("sessionId", cmd.absent)
            for index, call in enumerate(calls[2:]):
                self.assertEqual(call.request.get("clientSlot", 0), 1 - index)
                self.assertEqual(call.request["opts"]["sessionId"], methods.OPTION)
                self.assertEqual(call.expect.fields["events"], [])
                self.assertFalse(call.expect.fields["success"])
            self.assertTrue(methods.approved(plan))
            self.assertFalse(methods.approved(replace(plan, steps=plan.steps[:-1])))
