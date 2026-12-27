from dataclasses import replace
import unittest

import contract
from mongo80 import gridfs, runner_grid as grid
from mongo80.terms import Binary, Long, Millis, Violation, check


class RunnerGrid(unittest.TestCase):
    def test_delete_clears_all_files_and_chunks(self):
        plan = grid.program(0)
        _, files, chunks, delete, after_files, after_chunks, _ = plan.steps
        self.assertEqual(files.request["documents"][0]["_id"], grid.ORIGINAL.id)
        self.assertEqual([d["n"] for d in chunks.request["documents"]], [0, 1, 2])
        self.assertEqual(len(delete.expect.fields["events"]), 2)
        for read, initial in ((after_files, files), (after_chunks, chunks)):
            self.assertEqual(read.request["filter"], {})
            self.assertEqual(read.request["collection"], initial.request["collection"])
            with self.assertRaises(Violation):
                check(read.expect.fields["rows"], [initial.request["documents"][0]], {})

    def test_chunk_error_and_missing_file_have_distinct_failure_points(self):
        reads = [s.expect.fields for s in grid.program(1).steps if "data" in s.expect.fields]
        self.assertEqual([s["count"] for s in reads], [3, 7, 0])
        self.assertEqual(b"".join(s["data"].data for s in reads), grid.ORIGINAL.data)
        opened, = grid.program(2).steps[3:-1]
        self.assertEqual(opened.expect.fields["error"].fields["kind"], "file")
        delete, opened, read, status, _ = grid.program(3).steps[3:-1]
        self.assertEqual(delete.request["filter"], {"files_id": grid.ORIGINAL.id, "n": 1})
        self.assertTrue(opened.expect.fields["success"])
        self.assertIn("data", read.expect.absent)
        self.assertEqual(status.expect.fields["error"].fields["kind"], "chunk")

    def test_generated_upload_identity_binds_chunks_and_metadata(self):
        opened, write, close, _, _, files, chunks = grid.program(4).steps[3:-1]
        identity = gridfs.oid(17)
        stamp = Millis(12345)
        env = {}
        check(opened.expect.fields["id"], identity, env)
        part = {"_id": gridfs.oid(18), "files_id": identity, "data": Binary(grid.NEW.data[:4]), "n": 0}
        end = {"_id": gridfs.oid(19), "files_id": identity, "data": Binary(grid.NEW.data[4:]), "n": 1}
        doc = {"_id": identity, "uploadDate": stamp, "length": Long(5), "chunkSize": 4, "filename": "filename"}
        check(write.expect.fields["events"][-1]["command"].fields["documents"], [part], env)
        last, record = close.expect.fields["events"]
        check(last["command"].fields["documents"], [end], env)
        check(record["command"].fields["documents"], [doc], env)
        check(files.expect.fields["rows"], [doc], env)
        check(chunks.expect.fields["rows"], [part, end], env)
        for bad in ({"_id": grid.ORIGINAL.id}, {"uploadDate": Millis(12346)}, {"length": 5}, {"md5": "legacy"}):
            with self.assertRaises(Violation):
                check(files.expect.fields["rows"], [{**doc, **bad}], env)
        for bad in ({"n": 0}, {"files_id": grid.ORIGINAL.id}, {"data": Binary(b"")}, {"data": Binary(b"\x55", 1)}):
            with self.assertRaises(Violation):
                check(chunks.expect.fields["rows"], [part, {**end, **bad}], env)

    def test_truncating_the_generated_id_program_invalidates_its_witness(self):
        plan = grid.histories()[-1]
        with self.assertRaisesRegex(ValueError, "runner bucket program"):
            contract.validate([replace(plan, steps=plan.steps[:-2])], contract.rulebook(), "client")
