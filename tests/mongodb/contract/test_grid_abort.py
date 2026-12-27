from dataclasses import replace
import unittest

import contract
from mongo80 import grid_abort as model
from mongo80.terms import Binary, Bind, BsonLimit, ObjectId, Violation, check


class GridUploadAbort(unittest.TestCase):
    def test_literal_abort_and_distinct_downloads(self):
        p, = contract.compile_plans(model.SUITE)
        self.assertEqual(p, model.history())
        self.assertEqual([s.request["collection"] for s in p.steps if s.command == "drop"],
                         [model.BUCKET + ".files", model.BUCKET + ".chunks"])
        first, = (s for s in p.steps if s.request.get("keepUploadId"))
        self.assertIsInstance(first.expect.fields["id"], Bind)
        upload, = (s for s in p.steps if s.request["api"].endswith("open_upload_stream_with_id"))
        self.assertEqual(upload.request["opts"], {"chunkSizeBytes": 2})
        self.assertEqual(upload.request["id"], {"$gt": BsonLimit.MIN_KEY})
        start = p.steps.index(upload)
        write, abort = p.steps[start+1:start+3]
        self.assertEqual(write.request["data"], Binary(b"data"))
        rows = [e["command"].fields["documents"][0].fields for e in write.expect.fields["events"]]
        self.assertEqual([(r["n"], r["data"]) for r in rows], [(0, Binary(b"da")), (1, Binary(b"ta"))])
        self.assertTrue(all(r["files_id"] == upload.request["id"] for r in rows))
        command = abort.expect.fields["events"][0]["command"]
        selector, = command.fields["deletes"]
        check(selector, {"q": {"files_id": {"$eq": upload.request["id"]}}, "limit": 0}, {})
        with self.assertRaises(Violation):
            check(selector, {"q": {"files_id": upload.request["id"]}, "limit": 0}, {})
        a, b = [s for s in p.steps if s.request["api"].endswith("open_download_stream")]
        self.assertTrue(a.request["useUploadId"])
        self.assertNotIn("id", a.request)
        self.assertEqual(b.request["id"], upload.request["id"])
        self.assertEqual(b.expect.fields["error"].fields["kind"], "file")

    def test_original_chunk_is_the_only_survivor(self):
        p = model.history()
        pieces = [s for s in p.steps if s.request["api"] == "mongoc_stream_read"]
        self.assertEqual(b"".join(s.expect.fields["data"].data for s in pieces), model.FIRST.data)
        chunks = p.steps[-2].expect.fields["rows"]
        chunk, file = ObjectId(bytes(12)), ObjectId(bytes([1]) * 12)
        bindings = {"savedChunk": chunk, model.FIRST.id.name: file}
        row = {"_id": chunk, "files_id": file, "n": 0, "data": Binary(model.FIRST.data)}
        check(chunks, [row], bindings)
        for changed in ([], [row, row], [dict(row, _id=file)], [dict(row, data=Binary(b""))]):
            with self.assertRaises(Violation):
                check(chunks, changed, bindings)
        self.assertFalse(model.registered(replace(p, steps=p.steps[:-2])))
