from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import grid_client, gridfs
from mongo80.terms import Binary, Long, Millis, Unsupported, Violation, check


class GridTests(unittest.TestCase):
    def setUp(self):
        self.rows = sources.rows("gridfs")
        self.files = gridfs.examples(self.rows)

    def test_extracted_boundaries_and_byte_order(self):
        self.assertEqual([len(f.data) for f in self.files], [0, 1, 3, 4, 5, 8, 1])
        self.assertEqual([len(f.chunks()) for f in self.files], [0, 1, 1, 1, 2, 2, 1])
        for f in self.files:
            chunks = f.chunks()
            self.assertEqual(b"".join(p["data"].data for p in chunks), f.data)
            self.assertEqual([p["n"] for p in chunks], list(range(len(chunks))))
            self.assertTrue(all(p["files_id"] == f.id for p in chunks))
        self.assertEqual(self.files[-1].metadata, {"x": 1})
        self.assertEqual(self.files[4].chunks()[-1]["data"], Binary(bytes.fromhex("55")))
        for size in (False, 0, -1, 1.5):
            with self.assertRaises(Unsupported):
                replace(self.files[-1], size=size).chunks()

    def test_published_file_errors_have_separate_codes_and_readbacks(self):
        steps = gridfs.invalid_chunks(self.rows).steps
        lookups = [s for s in steps if s.command == "filemd5"]
        self.assertEqual([s.request["filemd5"] for s in lookups], [1, 1, 1, 2, 3, 1])
        for s, code in zip(lookups, (291, None, 50847, 50848, 50849, None), strict=True):
            if code is not None:
                check(s.expect, {"ok": 0, "code": code, "errmsg": "error"}, {})
                with self.assertRaises(Violation):
                    check(s.expect, {"ok": 0, "code": 2, "errmsg": "error"}, {})
            else:
                check(s.expect, {"ok": 1, "md5": self.files[1].legacy_digest}, {})
        initial, final = [s.expect.fields["cursor"].fields["firstBatch"] for s in steps if s.command == "find"]
        self.assertEqual(final[:1], initial)
        self.assertNotIn("data", final[1])
        self.assertEqual(final[2]["data"], 5)
        with self.assertRaises(Violation):
            check(final, initial, {})

    def test_file_id_cannot_select_another_bucket_or_ignore_a_chunk(self):
        plan = gridfs.explicit(self.rows, reopen=True)
        self.assertEqual(sum(step.reopen_before for step in plan.steps), 1)
        lookups = {(s.request["root"], s.request["filemd5"]): s for s in plan.steps if s.command == "filemd5"}
        for f in self.files:
            step = lookups["fs", f.id]
            check(step.expect, {"ok": 1, "md5": f.legacy_digest}, {})
            for invalid in ({"ok": 1}, {"ok": 1, "md5": f.data.hex()}, {"ok": 0, "md5": f.legacy_digest}):
                with self.assertRaises(Violation):
                    check(step.expect, invalid, {})
        f = self.files[4]
        with self.assertRaises(Violation):
            check(lookups["archive", f.id].expect, {"ok": 1, "md5": f.legacy_digest}, {})
        with self.assertRaises(Violation):
            check(lookups["fs", f.id].expect, {"ok": 1, "md5": self.files[3].legacy_digest}, {})

    def test_reverse_physical_order_cannot_satisfy_the_ordered_read(self):
        plan = gridfs.explicit(self.rows)
        file = self.files[5]
        parts = next(s for s in plan.steps if s.request.get("insert") == "fs.chunks").request["documents"]
        reversed_parts = [{k: v for k, v in p.items() if k != "_id"} for p in parts if p["files_id"] == file.id]
        self.assertEqual(reversed_parts, file.chunks()[::-1])
        step = next(s for s in plan.steps if s.request.get("find") == "fs.chunks"
                    and s.request["filter"]["files_id"] == file.id)
        batch = {"id": Long(0), "ns": "grid_legacy.fs.chunks", "firstBatch": reversed_parts}
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 1, "cursor": batch}, {})

    def test_unacknowledged_or_unjournaled_reopen_cannot_claim_recovery(self):
        plan = gridfs.explicit(self.rows, reopen=True)
        index, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        contract.recovery_boundary(plan, index)
        latest = plan.steps[index - 1]
        for wc in ({}, {"w": 1}, {"w": 0, "j": True}, {"w": 1, "j": False}, {"w": True, "j": True}):
            step = replace(latest, request={**latest.request, "writeConcern": wc})
            with self.assertRaisesRegex(ValueError, "recovery boundary"):
                contract.validate([replace(plan, steps=(*plan.steps[:index - 1], step, *plan.steps[index:]))],
                                  contract.rulebook())
        with self.assertRaisesRegex(ValueError, "recovery boundary"):
            contract.recovery_boundary(plan, 0)

    def test_streams_require_index_creation_once_and_no_legacy_command(self):
        regular, abort = grid_client.histories(self.rows)
        for history in (regular, abort):
            names = [e["name"] for s in history.steps for e in s.expect.fields["events"]]
            self.assertNotIn("filemd5", names)
            self.assertEqual(names[:5], ["find", "listIndexes", "createIndexes", "listIndexes", "createIndexes"])
            self.assertEqual(names.count("createIndexes"), 2)
        closed = [s for s in regular.steps if "client.grid_save" in s.rules]
        self.assertEqual(len(closed), 7)
        self.assertEqual([len(s.expect.fields["events"]) for s in closed],
                         [1 + int(len(f.data) % f.size != 0) for f in self.files[::-1]])
        example = self.files[-1]
        pattern = closed[0].expect.fields["events"][-1]["command"].fields["documents"][0]
        doc = example.info(Millis(1730000000000))
        check(pattern, doc, {})
        for bad in ({**doc, "md5": example.legacy_digest}, {**doc, "metadata": {}}, {**doc, "length": 2}):
            with self.assertRaises(Violation):
                check(pattern, bad, {})

    def test_empty_download_has_no_chunk_query_and_no_bytes(self):
        regular, _ = grid_client.histories(self.rows)
        reads = [s for s in regular.steps if s.request["api"] == "mongoc_stream_read"]
        self.assertEqual(len(reads), 21)
        reply = {"events": [], "count": Long(0), "success": True, "data": Binary(b"")}
        for s in reads[:3]:
            check(s.expect, reply, {})
            with self.assertRaises(Violation):
                check(s.expect, {**reply, "events": [{"name": "find"}]}, {})
        with self.assertRaises(Violation):
            check(reads[3].expect, reply, {})

    def test_abort_is_terminal_and_observable(self):
        _, plan = grid_client.histories(self.rows)
        stop = next(i for i, s in enumerate(plan.steps) if "client.grid_abort" in s.rules)
        write, status = plan.steps[stop + 1:stop + 3]
        self.assertEqual(write.expect.fields["count"], Long(-1))
        self.assertEqual(status.expect.fields["error"].fields["kind"], "protocol")
        with self.assertRaises(Violation):
            check(write.expect, {"events": [], "count": Long(1), "success": True}, {})
        with self.assertRaises(Violation):
            check(status.expect, {"events": [], "hasError": False, "success": True}, {})

    def test_missing_and_malformed_parts_cannot_be_short_reads(self):
        plans = list(grid_client.broken(sources.rows("gridfs_downloads")))
        for cause, plan in zip(("chunk", "chunk", "corrupt", "corrupt"), plans, strict=True):
            read, status = plan.steps[-4:-2]
            self.assertIn("client.grid_broken", read.rules)
            self.assertEqual(status.expect.fields["error"].fields["kind"], cause)
            self.assertIn("data", read.expect.absent)
            self.assertEqual(read.expect.fields["count"], Long(-1))
            self.assertIs(read.expect.fields["success"], False)
            error = {"domain": "gridfs", "kind": cause, "message": "bad part"}
            reply = {"events": [], "success": True, "hasError": True, "error": error}
            check(status.expect, reply, {})
            with self.assertRaises(Violation):
                check(status.expect, {**reply, "error": {**error, "kind": "file"}}, {})
