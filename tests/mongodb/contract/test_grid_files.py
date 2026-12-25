"""Reject lost chunks, stale handles and incorrect cleanup without opening a connection."""

from dataclasses import replace
import unittest

import contract
import driver
import driver_model
import sources
import wire
from mongo80 import grid_files as files, grid_removal, grid_retries, gridfs
from mongo80.terms import Binary, Long, Millis, Violation, check, resolve


def calls(plan, api):
    return [s for s in plan.steps if s.request["api"] == "mongoc_gridfs_" + api]


class FilesTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix("driver-" + files.PREFIX): p
                     for p in contract.compile_plans(files.SUITE)}

    def test_all_three_headers_and_the_seven_input_files(self):
        self.assertEqual(set(self.plans), {"0", "1", "3", "4", "5", "8", "stream", "single", "revisions", "damaged"})
        group = list(self.plans.values())
        apis = {s.request["api"] for plan in [*group, *grid_retries.histories()] for s in plan.steps}
        headers = {"mongoc-gridfs.h", "mongoc-gridfs-file.h", "mongoc-gridfs-file-list.h"}
        functions = {row["name"] for row in sources.rows("functions") if row["header"] in headers}
        self.assertEqual(len(functions), 36)
        self.assertFalse(functions - apis)
        for p in group:
            self.assertEqual(len(list(driver.inputs(p))), len(p.steps))
        for row, key in zip(sources.rows("gridfs"), ("0", "1", "3", "4", "5", "8", "stream"), strict=True):
            plan = self.plans[key]
            read, eof = calls(plan, "file_readv")
            self.assertEqual(read.expect.fields["data"], Binary(bytes.fromhex(row["data"])))
            self.assertEqual(eof.expect.fields["data"], Binary(b""))
            self.assertEqual(eof.expect.fields["events"], [])
            self.assertEqual(calls(plan, "file_set_md5")[0].request["value"], row["legacyDigest"])

    def test_metadata_recursion_stops_and_the_saved_shape_is_typed(self):
        for size in (0, 1, 3, 4, 5, 8):
            plan = self.plans[str(size)]
            first, clean, edit = calls(plan, "file_save")
            self.assertEqual(clean.expect.fields["events"], [])
            self.assertEqual(len(edit.expect.fields["events"]), 1)
            self.assertEqual(len(first.expect.fields["events"]), 3 if size else 1)
            if size:
                write, = calls(plan, "file_writev")
                self.assertEqual(len(write.expect.fields["events"]), 2 if size > 4 else 0)
                self.assertEqual(write.expect.fields["count"], Long(size))
                if size > 4:
                    early = write.expect.fields["events"][1]["command"].fields["updates"][0]
                    self.assertEqual(early["u"]["$set"]["length"], Long(4))
            env = {files.DATE.name: Millis(99)}
            events = first.expect.fields["events"]
            sent = [{**e, "command": resolve(e["command"].fields, env)} for e in events]
            check(events, sent, env)
            with self.assertRaises(Violation):
                check(events, sent[:-1], env)
            update = sent[-1]["command"]["updates"][0]
            self.assertEqual(update["u"]["$set"]["uploadDate"], Millis(99))
            for bad in ({"q": {"_id": gridfs.oid(99)}}, {"upsert": False},
                        {"u": {"$set": {**update["u"]["$set"], "length": size}}}):
                with self.assertRaises(Violation):
                    check(events[-1]["command"].fields["updates"][0], {**update, **bad}, env)

    def test_observe_stream_release_seek_errors_and_handle_identity(self):
        p = self.plans["stream"]
        source, = calls(p, "create_file_from_stream")
        with self.assertRaises(Violation):
            check(source.expect, {"success": True, "events": [], "released": False}, {})
        env = {files.GENERATED.name: gridfs.oid(101)}
        with self.assertRaises(Violation):
            check(calls(p, "file_get_id")[-1].expect.fields["id"], gridfs.oid(102), env)
        bad_seek, = [s for s in calls(p, "file_seek") if not s.expect.fields["success"]]
        self.assertTrue(bad_seek.expect.fields["invalid"])
        with self.assertRaises(Violation):
            check(p.steps[p.steps.index(bad_seek) + 1].expect.fields["position"], Long(0), {})
        rejected, = calls(p, "file_set_id")
        self.assertFalse(rejected.expect.fields["success"])
        self.assertEqual(rejected.expect.fields["error"].fields["kind"], "protocol")

    def test_list_and_deletion_distinguish_a_miss_from_corruption(self):
        p = self.plans["revisions"]
        self.assertEqual([s.expect.fields["found"] for s in calls(p, "file_list_next")], [True] * 3 + [False])
        self.assertFalse(calls(p, "file_list_error")[0].expect.fields["hasError"])
        self.assertTrue(calls(self.plans["damaged"], "file_list_error")[0].expect.fields["hasError"])
        self.assertFalse(calls(p, "remove_by_filename"))
        direct = [s for s in p.steps if s.command == "delete"]
        self.assertEqual(len(direct), 4)
        for i, step in enumerate(direct):
            field = "_id" if i % 2 == 0 else "files_id"
            ids = [gridfs.oid(n) for n in (1, 3, 5)] if i < 2 else []
            delete = step.request["command"]["deletes"]
            self.assertEqual(delete, [{"q": {field: {"$in": ids}}, "limit": 0}])
            with self.assertRaises(Violation):
                check(step.expect.fields["reply"], {"ok": 1, "n": len(ids) + 1}, {})
        for i, step in enumerate(calls(self.plans["single"], "remove_by_filename")):
            for event, field in zip(step.expect.fields["events"][1:], ("_id", "files_id"), strict=True):
                pattern = event["command"].fields["deletes"][0]["q"][field]["$in"]
                ids = [] if i else [gridfs.oid(1)]
                check(pattern, ids, {})
                with self.assertRaises(Violation):
                    check(pattern, [*ids, files.CONTROL[0].id], {})
        for step in p.steps:
            if "client.grid_files_scan" in step.rules:
                with self.assertRaises(Violation):
                    check(step.expect.fields["rows"], [], {})

    def test_private_peer_requires_canonical_delete_arrays(self):
        for case in grid_removal.PUBLIC:
            plan, replies = case.compile()
            self.assertEqual(len(replies), 7)
            self.assertEqual(len(replies[4]["cursor"]["firstBatch"]), case.count)
            self.assertFalse(contract.mandatory_reviews([plan], contract.rulebook()))
            self.assertEqual("client.grid_multiple_ids" in case.rules, case.count > 1)
            _, first, second = plan.steps[1].expect.fields["events"]
            for event in (first, second):
                body = {**event["command"].fields, "$db": "contract"}
                frame = wire.frame(1, body, "deletes")
                driver_model.verify_sequences(frame, event, case.hello(), {}, "delete", {"deletes"})
                if case.count > 1:
                    self.assertEqual(frame.count(b"\x071\0"), 1)
                    malformed = frame.replace(b"\x071\0", b"\x070\0")
                    with self.assertRaisesRegex(Violation, "duplicate BSON key"):
                        driver_model.verify_sequences(malformed, event, case.hello(), {}, "delete", {"deletes"})

    def test_refuse_an_unregistered_action_before_any_call(self):
        plan = self.plans["stream"]
        for step in (calls(plan, "create_file_from_stream")[0], calls(plan, "file_seek")[0]):
            bad = replace(step, request={**step.request, "path": "outside"})
            modified = replace(plan, steps=tuple(bad if s is step else s for s in plan.steps))
            with self.assertRaisesRegex(ValueError, "invalid GridFS file handle"):
                contract.validate([modified], contract.rulebook(), "client")
