import unittest

import contract
from mongo80.model import Model
from mongo80.terms import Long, Unsupported, Violation, check


class CatalogTests(unittest.TestCase):
    def test_failure_never_publishes_postimage_or_conflicting_index(self):
        histories = {h.name: h.steps for h in contract.compile_plans("catalog")}
        build = histories["unique-build"]
        check(build[1].expect, {"ok": 0, "code": 11000, "errmsg": "duplicate"}, {})
        for i, count in ((2, 1), (5, 2)):
            self.assertEqual(len(build[i].expect.fields["cursor"].fields["firstBatch"].members), count)
        unique = histories["atomic-unique"]
        failure = {"ok": 0, "code": 11000, "errmsg": "duplicate", "keyPattern": {"x": 1},
                   "keyValue": {"x": "alpha"}}
        check(unique[2].expect, failure, {})
        with self.assertRaises(Violation):
            check(unique[2].expect, {**failure, "keyValue": {"x": "other"}}, {})
        check(unique[3].expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "x": "alpha"}], {})
        invalid = histories["atomic-validation"]
        with self.assertRaises(Violation):
            check(invalid[2].expect, {"ok": 0, "code": 121, "errmsg": "invalid"}, {})
        check(invalid[3].expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "x": "alpha"}], {})
        check(invalid[-1].expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "x": 7}], {})

    def test_visibility_keeps_unique_constraint_and_drop_removes_it(self):
        m = Model("visibility", "c", "catalog_test")
        m.issue({"create": "c"})
        index = {"key": {"x": 1}, "name": "x_1", "unique": True}
        m.issue({"createIndexes": "c", "indexes": [index]})
        m.issue({"insert": "c", "documents": [{"_id": 1, "x": 1}]})
        m.issue({"collMod": "c", "index": {"name": "x_1", "hidden": True}})
        m.issue({"listIndexes": "c"})
        listed = m.steps[-1].expect
        m.issue({"collMod": "c", "index": {"name": "x_1", "hidden": False}})
        with self.assertRaises(Violation):
            check(listed, {"ok": 1, "cursor": {"id": Long(0), "ns": "catalog_test.c",
                  "firstBatch": [{"key": {"_id": 1}, "name": "_id_"}, index]}}, {})
        insert = {"insert": "c", "documents": [{"_id": 2, "x": 1}]}
        m.issue(insert)
        self.assertNotIn(2, m.state.data)
        m.issue({"dropIndexes": "c", "index": "x_1"})
        m.issue(insert)
        self.assertIn(2, m.state.data)

    def test_reject_invalid_update_preserves_preimage(self):
        m = Model("reject", "c", "catalog_test")
        m.issue({"create": "c", "validator": {"v": {"$gt": 0}}})
        m.issue({"insert": "c", "documents": [{"_id": 1, "v": 1}]})
        m.issue({"update": "c", "updates": [{"q": {}, "u": {"$set": {"v": 0}}}]})
        self.assertEqual(m.state.data[1]["v"], 1)
        check(m.steps[-1].expect, {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [
            {"code": 121, "index": 0, "errmsg": "rejected"}]}, {})

    def test_scope_and_ordering(self):
        m = Model("safe", "c")
        with self.assertRaises(Unsupported):
            m.issue({"dropDatabase": 1})
        summaries = contract.compile_plans("catalog")
        self.assertEqual(len(summaries), len({h.name for h in summaries}))
        for plan in summaries:
            for step in plan.steps:
                if step.command == "dropDatabase":
                    self.assertTrue(step.request["$db"].startswith("catalog_"))
