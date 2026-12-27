import unittest

from mongo80 import clustered as cl
from mongo80.terms import Long, Millis, Violation, check
import sources


class ClusteredTests(unittest.TestCase):
    def test_exact_identifier_shape_and_boolean_uniqueness(self):
        self.assertTrue(cl.valid(cl.BASE))
        for key in ({"_id": True}, {"_id": -1}, {"_id": 1, "t": 1}, {"id": 1}):
            self.assertFalse(cl.valid({**cl.BASE, "key": key}))
        for flag in (1, "true", None, False):
            self.assertFalse(cl.valid({**cl.BASE, "unique": flag}))
        rejected_cases = [p for p in cl.histories(sources.rows("clustered_dates")) if "invalid_" in p.name]
        self.assertEqual(len(rejected_cases), 7)
        for rejected in rejected_cases:
            create, listing = rejected.steps
            with self.assertRaises(Violation):
                check(create.expect, {"ok": 1}, {})
            self.assertEqual(listing.expect.fields["cursor"].fields["firstBatch"], [])

    def test_three_catalog_cases_from_the_driver(self):
        vectors = sources.rows("clustered")
        self.assertEqual([v["line"] for v in vectors], [43, 107, 207])
        exists, listing, index = cl.clients(vectors)
        fields = {**cl.BASE, "name": "test index"}
        for plan in (exists, listing, index):
            self.assertEqual(plan.steps[2].request["opts"], {"clusteredIndex": fields})
        self.assertEqual(listing.steps[-1].request["opts"]["filter"]["name"],
                         {"$eq": listing.steps[-1].request["collection"]})
        rows = index.steps[-1].expect.fields["rows"]
        known = {**fields, "v": Long(2), "clustered": True}
        check(rows, [known], {})
        for change in ({"v": "2"}, {"v": 2.0}, {"clustered": False}, {"hidden": True},
                       {"name": "_id_"}, {"unique": False}):
            with self.assertRaises(Violation):
                check(rows, [{**known, **change}], {})
        with self.assertRaises(Violation):
            check(rows, [known, known], {})

    def test_date_is_strict_and_documents_keep_prices(self):
        vector, = sources.rows("clustered_dates")
        query = cl.dated(vector).steps[2]
        self.assertEqual(query.request["filter"], {"_id": {"$gt": Millis(1647607620000)}})
        rows = query.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(rows, [{"_id": Millis(1647607800000), "quantity": 1, "totalOrderPrice": 10}])
        with self.assertRaises(ValueError):
            cl.dated({**vector, "bound": vector["bound"] - 1})

    def test_ordered_collision_preserves_original_and_stops(self):
        plan = cl.products(True)
        self.assertTrue(plan.steps[2].reopen_before)
        duplicate, read = plan.steps[5:7]
        error = {"index": 1, "code": 11000, "errmsg": "duplicate"}
        check(duplicate.expect, {"ok": 1, "n": 1, "writeErrors": [error]}, {})
        for wrong in (0, 2):
            with self.assertRaises(Violation):
                check(duplicate.expect, {"ok": 1, "n": wrong, "writeErrors": [error]}, {})
        rows = read.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([d["_id"] for d in rows], [4, 3, 2, 1])
        self.assertEqual(rows[2]["quantity"], 8)
        for scan in plan.steps[-2:]:
            pattern = scan.expect.fields["cursor"].fields["firstBatch"]
            check(pattern, rows[::-1], {})
            with self.assertRaises(Violation):
                check(pattern, [rows[0], *rows[:-1]], {})

    def test_physical_build_count_and_logical_catalog_count(self):
        for plan in (cl.products(), cl.products(True)):
            build, repeat = [s for s in plan.steps if s.command == "createIndexes"]
            for step, before in ((build, 1), (repeat, 2)):
                self.assertIn("clustered.physical", step.rules)
                self.assertEqual("clustered.count", step.review.rule)
                logical = {"ok": 1, "numIndexesBefore": before, "numIndexesAfter": 2}
                physical = {"ok": 1, "numIndexesBefore": before - 1, "numIndexesAfter": 1}
                for pattern, good, bad in ((step.expect, physical, logical), (step.review.expect, logical, physical)):
                    check(pattern, good, {})
                    with self.assertRaises(Violation):
                        check(pattern, bad, {})
                    with self.assertRaises(Violation):
                        check(pattern, {**good, "numIndexesAfter": 0}, {})
            stats = [s.expect for s in plan.steps if s.command == "collStats"]
            for expected, n in zip(stats, (1, 2, 1), strict=True):
                check(expected, {"ok": 1, "nindexes": n}, {})
                with self.assertRaises(Violation):
                    check(expected, {"ok": 1, "nindexes": n - 1}, {})
