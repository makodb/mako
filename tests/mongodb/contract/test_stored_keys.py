import unittest

import contract
import sources
from mongo80 import query, stored_keys, writes
from mongo80.terms import Unsupported, Violation, check


class StoredKeys(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("stored_keys")
        cls.plans = {p.name: p for p in contract.compile_plans("stored-keys")}

    def test_all_version_guards_and_inputs(self):
        index = [r for r in sources.rows("unified") if r["suite"].endswith(stored_keys.SUFFIX + ".json")]
        self.assertEqual(len(index), 59)
        self.assertEqual(sum(r["gate"] == "other-version" for r in index), 15)
        audited = {r["history"] for r in index if "checked" in r}
        self.assertEqual(len(audited), 44)
        self.assertEqual(audited, self.plans.keys() - {"driver-stored_access"})
        for item in self.inputs:
            self.assertEqual(set(item), {"suite", "testIndex", "documents", "arguments"})
            with self.assertRaises(Unsupported):
                stored_keys.published({**item, "outcome": []})

    def test_names_are_opaque_only_for_stored_values(self):
        for key in ("$a", "a.b"):
            writes.validate({key: 1}, stored=True)
            with self.assertRaises(Unsupported):
                writes.validate({key: 1})
            with self.assertRaises(Unsupported):
                query.simple(key)
        for key in ("$set", "$db", "a..b", "a.b\0c", ".".join(["a"] * 256)):
            with self.assertRaises(Unsupported):
                writes.validate({key: 1}, stored=True)
        with self.assertRaises(Unsupported):
            writes.replace({"_id": 1, "$a": 1}, set())
        with self.assertRaises(Unsupported):
            writes.insert({}, {"insert": "x", "documents": [{"_id": {"a.b": 1}}]}, set())

    def test_updates_select_only_the_named_object(self):
        for op in ("updateOne", "updateMany", "findOneAndUpdate"):
            for i, key in enumerate(("$a", "a.b", "$a", "a.b")):
                plan = self.plans[f"driver-stored_{op}_{i}"]
                update, read = plan.steps[-2:]
                self.assertIn("client.literal_update", update.rules)
                before = {"_id": 1, "foo": {}}
                if op == "findOneAndUpdate":
                    self.assertEqual(update.expect.fields["reply"].fields["value"], before)
                after = {**before, key: 1} if i < 2 else {**before, "foo": {key: 1}}
                self.assertEqual(read.expect.fields["rows"], [after])
                with self.assertRaises(Violation):
                    check(read.expect.fields["rows"], [{"_id": 1, "foo": {"a": {"b": 1}}}], {})

    def test_server_failure_and_dotted_id(self):
        failed, read = self.plans["driver-stored_insertOne_5"].steps
        self.assertFalse(failed.expect.fields["success"])
        self.assertEqual(failed.expect.fields["error"].fields["domain"], "server")
        self.assertEqual(len(failed.expect.fields["events"]), 1)
        self.assertEqual(read.expect.fields["rows"], [])
        rules = contract.rulebook()
        self.assertEqual("client.id_dotted", rules["client.id_restriction"]["publishedAgainst"])
        self.assertNotIn("mandatoryReview", rules["client.id_dollar"])
        pending, read = self.plans["driver-stored_insertOne_6"].steps
        self.assertTrue(all("client.id_dotted" in s.rules for s in (pending, read)))
        self.assertEqual(read.expect.fields["rows"], [{"_id": {"a.b": 1}}])
        self.assertEqual(read.review.rule, "client.id_restriction")
        check(read.review.expect, {"success": True, "rows": []}, {})
        with self.assertRaises(Violation):
            check(read.review.expect, {"success": True, "rows": read.expect.fields["rows"]}, {})

    def test_embedded_dollar_names_and_identifier_depth(self):
        programs = list(stored_keys.identifier_fields())
        self.assertEqual(len(programs), 6)
        for program in programs:
            insert, read = program.steps
            rows = read.expect.fields["cursor"].fields["firstBatch"]
            if program.name in {"identifier_dollar", "identifier_sibling", "identifier_deep"}:
                self.assertEqual(rows, [])
                error = {"index": 0, "code": 52, "errmsg": "dollar"}
                check(insert.expect, {"ok": 1, "n": 0, "writeErrors": [error]}, {})
                for bad in ({**error, "index": 1}, {**error, "code": 53}):
                    with self.assertRaises(Violation):
                        check(insert.expect, {"ok": 1, "n": 0, "writeErrors": [bad]}, {})
            else:
                self.assertEqual(rows, insert.request["documents"])
                check(insert.expect, {"ok": 1, "n": 1}, {})

    def test_path_and_literal_projection(self):
        result = self.plans["driver-stored_access"].steps[-1].expect.fields["rows"]
        self.assertEqual(result, [{"_id": 1, "dotted": 4, "dollar": 7, "literalChild": 8}])
        with self.assertRaises(Violation):
            check(result, [{**result[0], "path": 4}], {})
