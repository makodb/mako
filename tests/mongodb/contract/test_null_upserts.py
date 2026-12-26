"""The output key's presence carries information even when its value is null."""

from copy import deepcopy
from dataclasses import replace
import unittest

from mongo80 import null_upserts as n, writes
from mongo80.terms import Long, Unsupported, Violation, check


class NullUpserts(unittest.TestCase):
    def test_ordinary_null_then_absence(self):
        for kind in n.KINDS:
            with self.subTest(kind=kind):
                raw = n.ordinary(kind, False).steps
                self.assertIsNone(raw[0].expect.fields["upserted"][0].fields["_id"])
                self.assertIn("upserted", raw[2].expect.absent)
                c = n.ordinary(kind, True).steps
                first, second = [s.expect.fields["reply"] for s in c[:4:2]]
                check(first, {"matchedCount": 0, "modifiedCount": 0, "upsertedCount": 1, "upsertedId": None}, {})
                with self.assertRaises(Violation):
                    check(first, {"matchedCount": 0, "modifiedCount": 0, "upsertedCount": 1}, {})
                with self.assertRaises(Violation):
                    check(second, {**second.fields, "upsertedId": None}, {})
                self.assertEqual(c[-1].expect.fields["rows"], [{"_id": None, "value": 2}])

    def test_bulk_one_key_and_two_matched_models(self):
        for kind in n.KINDS:
            call = n.grouped(kind, True, True).steps[0]
            result = call.expect.fields["result"]
            entries = result["updateResults"]
            self.assertEqual(result["upsertedCount"], 1)
            self.assertEqual(result["matchedCount"], 2)
            self.assertIsNone(entries["0"]["upsertedId"])
            for key in ("1", "2"):
                self.assertNotIn("upsertedId", entries[key])
            copy = deepcopy(result)
            del copy["updateResults"]["0"]["upsertedId"]
            with self.assertRaises(Violation):
                check(result, copy, {})
            summary = n.grouped(kind, False, True).steps[0].expect.fields["result"]
            self.assertEqual(summary, {k: v for k, v in result.items() if k.endswith("Count")})
            self.assertIs(type(summary["modifiedCount"]), Long)

    def test_replacement_comparison_points(self):
        for driver in (False, True):
            plans = [p for p in n.histories(driver) if "_control_" in p.name]
            for plan, expected in zip(plans, (1, 0, 1), strict=True):
                step = plan.steps[1]
                if driver:
                    def count(r):
                        return r.fields["reply"].fields["modifiedCount"]
                else:
                    def count(r):
                        return r.fields["nModified"].value
                self.assertEqual(count(step.expect), expected)
                self.assertEqual(count(step.review.expect), 0)
                self.assertTrue(n.registered(plan, driver))
                self.assertFalse(n.registered(replace(plan, steps=plan.steps[:-1]), driver))
            step = n.grouped("replaceOne", True, driver).steps[0]
            if driver:
                self.assertEqual(step.expect.fields["result"]["modifiedCount"], 2)
                self.assertEqual(step.review.expect.fields["result"]["modifiedCount"], 1)
            else:
                self.assertEqual(step.expect.fields["nModified"], 2)
                self.assertEqual(step.review.expect.fields["nModified"], 1)

    def test_scope_stays_limited_to_one_null_key_and_value_changes(self):
        op = next(n.ops("updateOne"))
        for data, change in (({1: {"_id": 1}}, op), ({}, {**op, "u": {"$inc": {"value": 1}}})):
            with self.assertRaises(Unsupported):
                writes.update(data, {"update": "c", "updates": [change]}, set())
