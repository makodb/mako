from dataclasses import replace
import unittest

import contract
import bsoncodec
import contract_export
import published_grid_ids
import sources
from mongo80 import grid_ids
from mongo80.terms import Binary, BsonLimit, Violation, check


class GridIdTests(unittest.TestCase):
    def test_bson_limit_keys_are_payload_free_and_distinct(self):
        keys = {"lo": BsonLimit.MIN_KEY, "hi": BsonLimit.MAX_KEY}
        data = bytes.fromhex("0d000000 ff6c6f00 7f686900 00")
        self.assertEqual(bsoncodec.encode(keys), data)
        self.assertEqual(bsoncodec.decode(data), keys)
        self.assertEqual(bsoncodec.decode(bsoncodec.encode(grid_ids.LITERAL)), grid_ids.LITERAL)
        self.assertNotEqual(contract_export.term(BsonLimit.MIN_KEY), contract_export.term(255))
        for value in (255, -1, None, BsonLimit.MAX_KEY):
            with self.assertRaises(Violation):
                check(BsonLimit.MIN_KEY, value, {})

    def test_preserve_the_exact_id_and_limit_of_a_bucket_delete(self):
        for history in (grid_ids.CASES[1].compile(), grid_ids.CASES[3].compile()):
            step = history.steps[3]
            calls = step.expect.fields["events"]
            identity = step.request["id"]
            self.assertEqual(len(calls), 2 if step.expect.fields["success"] else 1)
            for i, event in enumerate(calls):
                stmt, = event["command"].fields["deletes"]
                key = ("_id", "files_id")[i]
                limit = 1 - i
                check(stmt, {"q": {key: {"$eq": identity}}, "limit": limit}, {})
                for bad in ({"q": {key: identity}, "limit": limit},
                            {"q": {key: {"$eq": identity}}, "limit": 1 - limit}):
                    with self.assertRaises(Violation):
                        check(stmt, bad, {})

    def test_read_bytes_and_avoid_chunk_lookup_on_a_miss(self):
        success = grid_ids.CASES[0].compile()
        reads = [s for s in success.steps if s.request["api"] == "mongoc_stream_read"]
        self.assertEqual([s.expect.fields["data"] for s in reads], [Binary(b"\x11\x22"), Binary(b""), Binary(b"")])
        self.assertEqual(reads[0].expect.fields["events"][0]["command"].fields["filter"],
                         {"files_id": {"$eq": grid_ids.FIRST.id}})
        missing = grid_ids.CASES[4].compile()
        open_stream, = missing.steps[3:-3]
        self.assertFalse(open_stream.expect.fields["success"])
        self.assertEqual(open_stream.expect.fields["error"].fields["kind"], "file")
        event, = open_stream.expect.fields["events"]
        self.assertEqual(event["command"].fields["filter"], {"_id": {"$eq": grid_ids.LITERAL}})

    def test_rename_is_an_update_only_and_never_upserts(self):
        for case in grid_ids.CASES[2::3]:
            plan = case.compile()
            step = plan.steps[3]
            self.assertEqual(step.request["api"], "mongoc_collection_update_one")
            self.assertTrue(step.expect.fields["success"])
            self.assertEqual(step.expect.fields["reply"].fields["matchedCount"], int(not case.missing))
            stmt, = step.expect.fields["events"][0]["command"].fields["updates"]
            good = {"q": step.request["filter"], "u": {"$set": {"filename": case.filename}}}
            check(stmt, good, {})
            for key in ("multi", "upsert"):
                check(stmt, {**good, key: False}, {})
                with self.assertRaises(Violation):
                    check(stmt, {**good, key: True}, {})

    def test_gridfs_coverage_preserves_missing_helper_scope_and_outcomes(self):
        rows = [r for r in sources.rows("unified") if r["suite"] == published_grid_ids.SUITE + ".json"]
        self.assertEqual([r["testIndex"] for r in rows], list(range(6)))
        self.assertEqual({r["history"] for r in rows}, {p.name for p in contract.compile_plans("grid-ids")})
        for i, (case, row) in enumerate(zip(grid_ids.CASES, rows, strict=True)):
            plan = case.compile()
            self.assertEqual("renameUpdateOnly" in row["checked"], i in (2, 5))
            self.assertEqual("missingFile" in row["checked"], i in (3, 4))
            if case.missing:
                self.assertEqual(tuple(s.expect.fields["rows"] for s in plan.steps[-3:-1]), grid_ids.documents())
            bad = replace(plan, steps=plan.steps[:-3] + plan.steps[-1:])
            with self.assertRaisesRegex(ValueError, "invalid GridFS equality program"):
                contract.validate([bad], contract.rulebook(), "client")
