import unittest

from mongo80 import qe_equality as e, qe_plain as p, qe_range as r, queryable as q
from mongo80.terms import Violation, check
import published_qe_equality
import published_qe_range
import sources


class PlainCommands(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")

    def test_five_original_cases_keep_the_client_errors(self):
        cases = [*published_qe_range.cases(self.inputs), *published_qe_equality.cases(self.inputs)]
        controls = [c for c in cases if "controlHistory" in c]
        self.assertEqual(len(controls), 5)
        self.assertEqual({c["controlHistory"] for c in controls}, {h.name for h in p.histories(self.inputs)})
        for item in controls:
            self.assertNotIn("explicitHistory", item)
            self.assertEqual(item["requires"], ["automaticQueryAnalysis"])
            index, = item["controlOperations"]
            self.assertEqual(index, len(item["operations"]) - 1)
            self.assertIn("expectError", item["operations"][index])

    def test_server_and_item_errors_and_bson_type(self):
        for name in ("Decimal", "Double"):
            d = r.Domain(name)
            step = p.plain_insert(d)
            self.assertEqual(step.request["clientSlot"], 1)
            self.assertIs(type(step.request["document"][d.path]), int)
            check(step.expect.fields["error"], {"domain": "server", "code": 121, "message": "invalid"}, {})
            item = {"index": 0, "code": 121, "errmsg": "invalid"}
            reply = {"insertedCount": 0, "writeErrors": [item]}
            expected = step.expect.fields["reply"]
            check(expected, reply, {})
            for change in ({"insertedId": 0}, {"writeErrors": [{**item, "code": 11000}]}, {"insertedCount": 1}):
                with self.assertRaises(Violation):
                    check(expected, {**reply, **change}, {})
        with self.assertRaises(ValueError):
            p.unbounded(r.Domain("DoublePrecision"), self.inputs)

    def test_empty_and_populated_bound_use_same_plain_command(self):
        for name in ("Double", "Decimal"):
            d = r.Domain(name)
            h = p.unbounded(d, self.inputs)
            before, after = [s for s in h.steps if p.BOUND in s.rules]
            self.assertEqual(before.request, after.request)
            self.assertEqual(before.request["clientSlot"], 1)
            self.assertEqual(before.request["opts"], {"sort": {"_id": 1}})
            self.assertIs(type(before.request["filter"][d.path]["$gte"]), int)
            write, = [i for i, s in enumerate(h.steps) if s.request["api"] == "mongoc_collection_insert_one"
                      and "clientSlot" not in s.request]
            self.assertLess(h.steps.index(before), write)
            self.assertLess(write, len(h.steps) - 2)
            self.assertIs(after, h.steps[-2])
            row, = h.steps[-1].expect.fields["rows"]
            check(row, d.doc(0), {})
            with self.assertRaises(Violation):
                check(row, d.doc(0, wrong=True), {})

    def test_unindexed_lookup_distinguishes_storage_and_application(self):
        case = e.Case(e.UNINDEXED, 1)
        query, read, stored = p.unindexed(self.inputs).steps[-3:]
        self.assertEqual(query.request["filter"], {case.path: case.original})
        self.assertEqual(query.request["clientSlot"], 1)
        self.assertEqual(query.expect.fields["rows"], [])
        self.assertEqual(read.request["filter"], {"_id": 1})
        self.assertNotIn("clientSlot", read.request)
        self.assertEqual(stored.request["clientSlot"], 1)
        with self.assertRaises(Violation):
            check(stored.expect.fields["rows"], case.after(), {})
