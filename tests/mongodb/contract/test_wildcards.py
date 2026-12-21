import unittest

from mongo80 import wildcards as wc
from mongo80.terms import Violation, check
import sources


class WildcardTests(unittest.TestCase):
    def test_versioned_compound_examples_and_regular_keys(self):
        for expected, spec in [*wc.single(), *wc.compound()]:
            with self.subTest(name=spec["name"]):
                self.assertIs(wc.accepts(spec), expected)
        self.assertFalse(wc.accepts(wc.index("ttl", expireAfterSeconds=1)))
        self.assertFalse(wc.accepts(wc.index("unique", unique=True)))
        self.assertTrue(wc.accepts(wc.index("reverse", key={"$**": -1})))
        for paths in ({"a": 2}, {"a": 1.0}, {"a": 1, "a.b": 1}):
            with self.assertRaises(ValueError):
                wc.accepts(wc.index("outside", paths))

    def test_projection_membership_uses_field_boundaries(self):
        vector, = sources.rows("wildcard_products")
        include, exclude = [wc.index("catalog", p) for p in vector["projections"]]
        self.assertTrue(wc.covers(include, "attributes.size.height"))
        self.assertFalse(wc.covers(include, "attributes.sizes"))
        self.assertFalse(wc.covers(exclude, "attributes.memory"))
        self.assertTrue(wc.covers(exclude, "attributes.memoryType"))
        for include in (True, False):
            plan = wc.products(vector, include)
            first, second, third, missing, after = [s for s in plan.steps if s.command == "find"]
            self.assertEqual(first.expect.fields["cursor"].fields["firstBatch"][0]["item"], "laptop")
            self.assertEqual(second.expect.fields["cursor"].fields["firstBatch"][0]["item"], "t-shirt")
            self.assertNotIn("hint", third.request)
            self.assertIn("hint", missing.request)
            self.assertNotIn("hint", after.request)
            with self.assertRaises(Violation):
                check(missing.expect, {"ok": 1}, {})

    def test_catalog_preserves_projection_types_and_compound_order(self):
        reg = {"name": "_id_", "key": {"_id": 1}}
        spec = wc.index("fields", {"item.size": True, "color": True}, {"category": 1, "$**": 1})
        rows = wc.entries([spec])
        check(rows, [spec, reg], {})
        for bad in ({"key": {"$**": 1, "category": 1}}, {"wildcardProjection": {"item.size": 1, "color": 1}},
                    {"wildcardProjection": {"item": {"size": True}, "color": True}},
                    {"wildcardProjection": {"color": True, "item.size": True}}):
            with self.assertRaises(Violation):
                check(rows, [reg, {**spec, **bad}], {})

    def test_disjoint_signatures_survive_repetition_and_single_drop(self):
        builds = [s for s in wc.signatures().steps if s.command == "createIndexes"]
        for step, total in zip(builds, (2, 3, 3), strict=True):
            self.assertEqual(step.expect.fields["numIndexesAfter"].value, total)
        _, issued, listing = wc.client().steps
        event, = issued.expect.fields["events"]
        check(event["command"], {"createIndexes": issued.request["collection"], "indexes": wc.books()}, {})
        with self.assertRaises(Violation):
            check(listing.expect.fields["rows"], wc.books(), {})
        with self.assertRaises(Violation):
            check(event["command"], {"createIndexes": issued.request["collection"], "indexes": wc.books()[::-1]}, {})
