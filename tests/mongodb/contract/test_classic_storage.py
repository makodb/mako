import unittest

from mongo80 import classic_storage as s, queryable as q
from mongo80.terms import Code, ObjectId, Timestamp, Violation, check
import published_classic_predicates as predicates
import published_classic_special as special
import published_classic_types as typed
import sources


class PlainStorage(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.rows = [r for model in (predicates, special, typed) for r in model.cases(cls.inputs)
                    if r.get("controlHistory", "").startswith("qe-control-")]

    def test_shared_plain_writes_retain_each_source_input(self):
        self.assertEqual(len(self.rows), 13)
        self.assertEqual({r["controlHistory"] for r in self.rows}, {h.name for h in s.histories(self.inputs)})
        for row in self.rows:
            self.assertEqual(row["controlOperations"], [0])
            self.assertIn("automaticQueryAnalysis", row["requires"])
            self.assertIn("expectError", row["operations"][0])
            self.assertNotIn("explicitHistory", row)
        for flag in (True, False):
            h = s.schema_control(flag)
            rows = [r for r in self.rows if r["controlHistory"] == h.name]
            self.assertEqual(len(rows), 1 if flag else 5)
            for r in rows:
                seed, = [c for c in r["initialData"] if c["collectionName"] == q.COLL]
                self.assertNotIn("createOptions", seed)
                doc = r["operations"][0]["arguments"]["document"]
                self.assertEqual(doc, h.steps[-2].request["document"])
                check(h.steps[-1].expect.fields["rows"], [doc], {})
                with self.assertRaises(Violation):
                    check(h.steps[-1].expect.fields["rows"], [{"_id": 1, "encrypted_null": None}], {})

    def test_encrypted_storage_checks_are_independent_of_automatic_text(self):
        for i in (18, 19, 20, 21):
            h = s.program(i, self.inputs)
            action, = [step for step in h.steps if s.CHECK in step.rules and step.command in ("update", "insert")]
            expected = action.expect.fields
            self.assertFalse(expected["success"])
            check(expected["error"], {"message": "check", "code": 121, "domain": "server"}, {})
            with self.assertRaises(Violation):
                check(expected["error"], {"message": "check", "code": 2, "domain": "server"}, {})
            self.assertEqual(len(h.steps[-1].expect.fields["rows"].members), 2)
            if i == 19:
                self.assertEqual(h.steps[-2].request["collection"], s.OTHER)
                self.assertEqual(h.steps[-2].expect.fields["rows"], [])
            if i in (20, 21):
                doc = action.request["document"]
                self.assertNotIn("_id", doc)
                if i == 21:
                    self.assertEqual(doc["random"], Timestamp(0))
                sent, = expected["events"][0]["command"].fields["documents"]
                check(sent, {"_id": ObjectId(bytes(12)), **doc}, {})
                with self.assertRaises(Violation):
                    check(sent, {"_id": 17, **doc}, {})

    def test_literal_predicates_and_cursor_results(self):
        text = s.program(0, self.inputs).steps[-2]
        self.assertEqual(text.request["filter"], {"$text": {"$search": "search text"}})
        self.assertFalse(text.expect.fields["success"])
        script = s.program(1, self.inputs).steps[-2]
        self.assertEqual(script.request["filter"], {"$where": Code("function() { return true }")})
        with self.assertRaises(Violation):
            check(script.expect.fields["rows"], [], {})
        values = s.program(22, self.inputs).steps[-2].expect.fields["reply"]
        check(values, {"ok": 1., "values": []}, {})
        with self.assertRaises(Violation):
            check(values, {"ok": 1., "values": [None]}, {})
