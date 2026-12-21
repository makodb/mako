from dataclasses import replace
import unittest

import contract
import driver
import sources
from mongo80 import concern_files as files, map_reduce as mr
from mongo80.terms import Code, Long, Number, ObjectId, Ref, Unsupported, Violation, check


class GridAndMapFailures(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.programs = [files.compile_program(r) for r in sources.rows("concern_files")]

    def test_fault_targets_chunk_or_file_publication_after_the_seed(self):
        for offset, plan in enumerate(self.programs[:2]):
            i, call, skip = driver.concern_position(plan)
            self.assertEqual(skip, 1 + offset)
            self.assertEqual(call.request["api"], "mongoc_stream_close")
            self.assertEqual(call.expect.fields["status"], 1)
            events = call.expect.fields["events"]
            self.assertEqual(len(events), 1 + offset)
            collection = events[offset]["command"].fields["insert"]
            self.assertTrue(collection.endswith(".files" if offset else ".chunks"))
            status, abort, destroy = plan.steps[i+1:i+4]
            self.assertEqual(status.expect.fields["error"].fields["code"], Long(79))
            self.assertEqual(abort.command, "delete")
            self.assertEqual(destroy.request["api"], "mongoc_stream_destroy")
            read, chunks = (s for s in plan.steps if "client.grid_wc_files" in s.rules)
            self.assertEqual(len(read.expect.fields["rows"]), 1 + offset)
            self.assertEqual(chunks.expect.fields["rows"], [])
            other = replace(call, request={**call.request, "concernEvent": offset + 1})
            with self.assertRaisesRegex(ValueError, "monitored command"):
                driver.concern_position(replace(plan, steps=tuple(other if s is call else s for s in plan.steps)))

    def test_published_file_references_the_generated_id_even_after_abort(self):
        plan = self.programs[1]
        read, _ = (s for s in plan.steps if "client.grid_wc_files" in s.rules)
        meta = read.expect.fields["rows"][1].fields
        self.assertEqual(meta["length"], Long(5))
        self.assertEqual(meta["_id"], Ref("upload"))
        with self.assertRaises(Violation):
            check(meta["_id"], ObjectId(bytes(12)), {"upload": files.FIRST.id})

    def test_file_selection_is_explicit_for_deletes_and_renames(self):
        delete, named, rename, many = self.programs[2:6]
        self.assertEqual(driver.concern_position(delete)[1].request["id"], files.FIRST.id)
        self.assertEqual(driver.concern_position(named)[1].request["filter"], {"_id": {"$in": [files.FIRST.id]}})
        self.assertEqual(driver.concern_position(rename)[1].request["filter"], {"_id": {"$eq": files.FIRST.id}})
        self.assertEqual(driver.concern_position(many)[1].request["filter"], {"filename": "filename"})
        for plan in (delete, named):
            self.assertEqual([s.command for s in plan.steps if s.command == "delete"], ["delete"])

    def test_reduction_predictions_depend_on_inputs_and_the_exact_functions(self):
        plan = self.programs[-1]
        _, call, skip = driver.concern_position(plan)
        self.assertEqual(skip, 0)
        command = call.request["command"]
        self.assertEqual(command["map"], Code(mr.INCREMENT))
        self.assertEqual(mr.totals(files.INPUT, command, set()), {0: 35})
        self.assertEqual(mr.totals([{"x": 9}, {"x": -2}], command, set()), {0: 9})
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": Number(0), "value": Number(35)}])
        with self.assertRaises(Unsupported):
            mr.totals(files.INPUT, {**command, "reduce": Code(mr.SUM)}, set())
        positive, = (s for s in mr.increment().steps if s.command == "mapReduce")
        self.assertIn("map.increment", positive.rules)
        check(positive.expect, {"ok": 1, "result": positive.request["out"]["replace"]}, {})
