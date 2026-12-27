from dataclasses import replace
import unittest

import contract
import driver_model
from mongo80 import client_modify as modify
from mongo80.terms import Long, Unsupported, Violation, check


class ModifyTests(unittest.TestCase):
    def test_inputs_and_getters_are_snapshots(self):
        calls = []
        b = modify.Builder(calls, 0)
        doc = {"$set": {"x": 4}}
        b.set("update", doc)
        doc["$set"]["x"] = 9
        b.get("update")
        self.assertEqual(calls[-2].request["input"], {"$set": {"x": 4}})
        calls[-1].expect.fields["value"]["$set"]["x"] = 11
        b.set("update", None)
        self.assertFalse(calls[-1].expect.fields["success"])
        b.get("update")
        self.assertEqual(calls[-1].expect.fields["value"], {"$set": {"x": 4}})
        b.append({"comment": "a"})
        b.append(None)
        self.assertTrue(calls[-1].expect.fields["success"])
        with self.assertRaises(Unsupported):
            b.append({"comment": "b"})
        b.get("extra")
        self.assertEqual(calls[-1].expect.fields["value"], {"comment": "a"})

    def test_handle_lifetime_and_ranges(self):
        c = modify.AtomicClient("test")
        b = modify.Builder(c.calls, 1)
        for key, value in (("flags", 8), ("flags", False), (modify.BYPASS, 1),
                           (modify.LIMIT, -1), (modify.LIMIT, 2**32)):
            with self.assertRaises(Unsupported):
                b.set(key, value)
        b.set("update", {"$inc": {"x": 1}})
        b.set(modify.LIMIT, 2**32 - 1)
        b.get(modify.LIMIT)
        self.assertIs(type(c.calls[-1].expect.fields["value"]), Long)
        with self.assertRaises(Unsupported):
            b.submit(c, {})
        b.destroy()
        with self.assertRaises(Unsupported):
            b.get("update")
        with self.assertRaises(Unsupported):
            b.destroy()

    def test_command_requires_current_settings_and_omits_disabled_values(self):
        plan = modify.submissions()
        steps = [s for s in plan.steps if s.command == "findAndModify"]
        self.assertEqual([s.expect.fields["success"] for s in steps], [True] * 4 + [False, True])
        for step in steps:
            self.assertEqual(set(step.request), {"api", "collection", "filter", "modifySlot"})
            pattern = step.expect.fields["events"][0]["command"]
            check(pattern, pattern.fields, {})
            for field in modify.OPTIONAL:
                wrong = dict(pattern.fields)
                if field in wrong:
                    del wrong[field]
                else:
                    wrong[field] = True
                with self.assertRaises(Violation):
                    check(pattern, wrong, {})
        self.assertEqual(steps[1].expect.fields["events"][0]["command"].fields["maxTimeMS"], 60000)
        self.assertIn("maxTimeMS", steps[2].expect.fields["events"][0]["command"].absent)
        self.assertTrue(steps[3].expect.fields["events"][0]["command"].fields["bypassDocumentValidation"])

    def test_storage_cannot_be_replaced_by_the_wire_expectation(self):
        self.assertIn(modify.snapshots(), driver_model.local_plans())
        plan = modify.submissions()
        self.assertNotIn(plan, driver_model.local_plans())
        for patch in ({"modifySlot": 1}, {"update": {"$inc": {"x": 99}}}):
            steps = tuple(replace(s, request={**s.request, **patch}) if s.command == "findAndModify"
                          else s for s in plan.steps)
            with self.assertRaisesRegex(ValueError, "invalid settings lifetime"):
                contract.validate([replace(plan, steps=steps)], contract.rulebook(), "client")
