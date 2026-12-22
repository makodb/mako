import unittest
from dataclasses import replace

import contract
import driver
from mongo80 import grid_copy, gridfs
from mongo80.terms import Binary, Long, Millis, Violation, check


class GridCopyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix("driver-grid_copy_"): p
                     for p in contract.compile_plans("grid-copy")}

    def test_chunk_boundaries_and_destination_bytes(self):
        expected = {"empty": [], "one": [1], "exact": [256] * 4, "remainder": [257] * 4 + [23],
                    "errors": [128] * 4 + [1]}
        self.assertEqual(set(self.plans), set(expected))
        for name, plan in self.plans.items():
            with self.subTest(name=name):
                self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
                upload, = [c for c in plan.steps if "client.grid_copy_in" in c.rules]
                chunks = [e["command"].fields["documents"][0].fields for e in upload.expect.fields["events"]
                          if e["name"] == "insert"][:-1]
                self.assertEqual([c["n"] for c in chunks], list(range(len(chunks))))
                self.assertEqual([len(c["data"].data) for c in chunks], expected[name])
                data = bytes(i % 256 for i in range(sum(expected[name])))
                self.assertEqual(b"".join(c["data"].data for c in chunks), data)
                download = next(c for c in reversed(plan.steps) if "client.grid_copy_out" in c.rules)
                self.assertTrue(download.expect.fields["success"])
                events = download.expect.fields["events"]
                self.assertEqual([e["name"] for e in events], ["find"] * (2 if data else 1))
                if data:
                    self.assertEqual(events[1]["command"].fields["sort"], {"n": 1})
                saved = plan.steps[-2]
                result = {"events": [], "success": True, "data": Binary(data), "count": Long(len(data))}
                check(saved.expect, result, {})
                for bad in ({"data": Binary(data + b"x")}, {"count": Long(len(data) - 1)}):
                    with self.assertRaises(Violation):
                        check(saved.expect, {**result, **bad}, {})

    def test_generated_parent_chunk_identity_and_persisted_file(self):
        for name in ("empty", "remainder"):
            calls = self.plans[name].steps
            upload, = [c for c in calls if "client.grid_copy_id" in c.rules]
            inserts = [e["command"].fields["documents"][0] for e in upload.expect.fields["events"]
                       if e["name"] == "insert"]
            env = {}
            parent = gridfs.oid(99)
            timestamp = Millis(1730000000000)
            data = b""
            for i, expected in enumerate(inserts[:-1]):
                payload = expected.fields["data"]
                data += payload.data
                row = {"_id": gridfs.oid(i), "files_id": parent, "n": i, "data": payload}
                check(expected, row, env)
            info = {"_id": parent, "length": Long(len(data)), "chunkSize": upload.request["opts"]["chunkSizeBytes"],
                    "filename": "transfer.bin", "metadata": {"case": name}, "uploadDate": timestamp}
            check(inserts[-1], info, env)
            check(upload.expect.fields["id"], parent, env)
            with self.assertRaises(Violation):
                check(upload.expect.fields["id"], gridfs.oid(98), env)
            saved, parts = [c.expect.fields["rows"] for c in calls if "client.grid_copy_check" in c.rules]
            check(saved, [info], env)
            for error in ({"uploadDate": Millis(1)}, {"_id": gridfs.oid(98)}, {"md5": "unused"}):
                with self.assertRaises(Violation):
                    check(saved, [{**info, **error}], env)
            if parts:
                with self.assertRaises(Violation):
                    check(parts[-1], {**row, "_id": gridfs.oid(0)}, env)

    def test_transfer_never_consumes_descriptor_ownership(self):
        for plan in self.plans.values():
            for i, call in enumerate(plan.steps):
                if call.request["api"] not in grid_copy.APIS:
                    continue
                before, after = plan.steps[i - 1], plan.steps[i + 1]
                self.assertEqual(before.request["api"], "mongoc_stream_file_get_fd")
                self.assertEqual(before, after)
                opened = {"success": True, "events": [], "open": True, "original": True, "invalidated": False}
                check(after.expect, opened, {})
                for key in ("open", "original", "invalidated"):
                    with self.assertRaises(Violation):
                        check(after.expect, {**opened, key: not opened[key]}, {})
                pos = i + 2
                if call.request["api"] == "mongoc_gridfs_bucket_download_to_stream" and (
                        call.expect.fields["success"] or call.expect.fields["error"].fields["kind"] == "file"):
                    flush, descriptor = plan.steps[pos:pos + 2]
                    self.assertEqual(flush.request["api"], "mongoc_stream_flush")
                    check(flush.expect, {"success": True, "events": [], "status": 0}, {})
                    self.assertEqual(descriptor, before)
                    pos += 2
                closed = next(c for c in plan.steps[pos:] if c.request["api"] == "mongoc_stream_file_get_fd")
                check(closed.expect, {**opened, "open": False, "original": False, "invalidated": True}, {})
                with self.assertRaises(Violation):
                    check(closed.expect, opened, {})

    def test_failure_scope_and_retry(self):
        calls = self.plans["errors"].steps
        operations = [c for c in calls if c.request["api"] in grid_copy.APIS]
        self.assertEqual([c.expect.fields["success"] for c in operations], [False, False, True, False, True])
        self.assertEqual([c.expect.fields["error"].fields["kind"] for c in operations
                          if "error" in c.expect.fields], ["file", "stream", "stream"])
        abort, = operations[1].expect.fields["events"]
        self.assertEqual(abort["name"], "delete")
        delete, = abort["command"].fields["deletes"]
        self.assertEqual(delete.fields, {"q": {"files_id": {"$eq": gridfs.oid(71)}}, "limit": 0})
        self.assertEqual({c.request["id"] for c in operations}, {gridfs.oid(71)})
        self.assertEqual(operations[3].expect.fields["events"], operations[4].expect.fields["events"])

    def test_invalid_caller_lifetime_or_substitution_is_rejected(self):
        p = self.plans["remainder"]
        for api in ("mongoc_stream_file_new", "mongoc_stream_flush", "mongoc_stream_close", "mongoc_stream_destroy"):
            steps = tuple(c for c in p.steps if c.request["api"] != api)
            with self.assertRaisesRegex(ValueError, "caller stream"):
                contract.validate([replace(p, steps=steps)], contract.rulebook(), "client")
        altered = tuple(replace(c, request={**c.request, "useGenerated": False})
                        if "useGenerated" in c.request else c for c in p.steps)
        with self.assertRaisesRegex(ValueError, "caller stream"):
            contract.validate([replace(p, steps=altered)], contract.rulebook(), "client")
