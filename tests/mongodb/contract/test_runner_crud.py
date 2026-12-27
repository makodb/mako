from copy import deepcopy
import unittest

import contract
import sources
from mongo80 import collection_bulk, runner_crud
from mongo80.terms import Unsupported, Violation, check


class RunnerCrud(unittest.TestCase):
    def setUp(self):
        self.rows = {r["testIndex"]: r for r in sources.rows("runner_crud")}

    def test_inputs_exclude_assertions(self):
        self.assertEqual(set(self.rows), {0, 1, 3})
        for row in self.rows.values():
            self.assertEqual(set(row), {"testIndex", "method", "arguments", "initial", "level"})
            with self.assertRaises(Unsupported):
                runner_crud.compile_program({**row, "outcome": []})

    def test_ordered_counts_retain_the_original_upsert_position(self):
        plan = runner_crud.compile_program(self.rows[0])
        execute, = (s for s in plan.steps if s.request["api"] == collection_bulk.PREFIX + "execute")
        result = collection_bulk.unified_result(execute.expect.fields["reply"])
        self.assertEqual(result, {"deletedCount": 2, "insertedCount": 2, "matchedCount": 3, "modifiedCount": 3,
                                  "upsertedCount": 1, "upsertedIds": {"5": 4}})
        self.assertEqual(plan.steps[-1].expect.fields["rows"],
                         [{"_id": 2, "x": 24}, {"_id": 3, "x": 34}, {"_id": 4, "x": 44}])

    def test_unordered_inserts_reject_only_one_original_duplicate_position(self):
        plan = runner_crud.compile_program(self.rows[1])
        _, call, final = plan.steps
        self.assertFalse(call.request["opts"]["ordered"])
        self.assertEqual(final.expect.fields["rows"], [{"_id": i, "x": i * 11} for i in (1, 2, 3)])
        reply = call.expect.fields["reply"]
        errors = [{"index": i, "code": 11000, "errmsg": "duplicate"} for i in range(3)]
        for error in errors[:2]:
            check(reply, {"insertedCount": 2, "writeErrors": [error]}, {})
        for count, entries in ((2, errors[2:]), (1, errors[:1]), (1, errors[:2]), (3, [])):
            with self.assertRaises(Violation):
                check(reply, {"insertedCount": count, "writeErrors": entries}, {})
        changed = deepcopy(self.rows[1])
        changed["arguments"]["documents"][0]["x"] += 1
        with self.assertRaises(Unsupported):
            runner_crud.compile_program(changed)

    def test_writing_pipeline_uses_a_preexisting_empty_target(self):
        _, create, run, output, original = runner_crud.compile_program(self.rows[3]).steps
        self.assertEqual(create.request["command"], {"create": output.request["collection"]})
        self.assertEqual(run.request["collectionReadConcern"], "majority")
        self.assertEqual(output.expect.fields["rows"], original.expect.fields["rows"][1:])
        self.assertEqual(run.expect.fields["rows"], [])
