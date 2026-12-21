import unittest

import contract
import examples
import sources
from mongo80.output import example, indexed
from mongo80.terms import Long, Unsupported, Violation, check


class OutputTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p.steps for p in contract.compile_plans("output")}

    def test_output_overwrites_old_documents_and_enforces_the_copied_index(self):
        steps = self.cases["output_replace"]
        [out] = [s for s in steps if s.command == "aggregate"]
        pattern = out.expect.fields["cursor"]
        check(pattern, {"ns": "db.source", "id": Long(0), "firstBatch": []}, {})
        for key, wrong in (("id", Long(3)), ("firstBatch", [{"_id": 2}])):
            with self.assertRaises(Violation):
                check(pattern, {"ns": "db.source", "id": Long(0), "firstBatch": [], key: wrong}, {})
        rows = [s.expect.fields["cursor"].fields["firstBatch"] for s in steps if s.command == "find"]
        self.assertEqual(rows[0], [{"_id": i, "x": i * 10, "batch": 42} for i in (2, 3)])
        self.assertEqual(rows[1], rows[0])
        self.assertEqual([r["_id"] for r in rows[-1]], [1, 2, 3])
        self.assertIn("writeErrors", steps[-3].expect.fields)
        self.assertEqual(sum(s.reopen_before for s in self.cases["output_restart"]), 1)

    def test_failures_cannot_publish_a_partial_replacement(self):
        for existing in (False, True):
            o = example("negative", duplicate=True)
            dst = o.destination
            if existing:
                indexed(o)
            previous = dict(dst.state.data)
            pipeline = [] if existing else [{"$set": {"_id": "$x"}}]
            o.run([*pipeline, {"$out": dst.collection}])
            self.assertEqual(o.steps[-1].expect.fields["ok"].value, 0)
            self.assertIn("output.rollback", o.steps[-1].rules)
            self.assertEqual(dst.state.data, previous)
            self.assertEqual(dst.state.catalog.exists, existing)
        rows = [s.expect.fields["cursor"].fields["firstBatch"] for s in self.cases["output_validation"]
                if s.command == "find"]
        self.assertEqual(rows[0], [{"_id": 9, "x": 2}])
        self.assertEqual(rows[1], rows[-1])
        self.assertEqual(rows[2], rows[1])

    def test_absent_and_empty_collections_are_not_interchangeable(self):
        for name, size in (("position", 0), ("new_conflict", 0), ("create", 1), ("cross", 1)):
            steps = self.cases["output_" + name]
            listed = [s.expect.fields["cursor"].fields["firstBatch"]
                      for s in steps if s.command == "listCollections"]
            self.assertEqual(len(listed[-1]), size)
            if size:
                reads = [s.expect.fields["cursor"].fields["firstBatch"] for s in steps if s.command == "find"]
                self.assertEqual(reads[1], [])

    def test_c_batch_zero_and_positive_and_validation_errors(self):
        for name, cursor, success in (("complete", {}, True), ("unique", {"batchSize": 3}, False)):
            [call] = [s for s in self.cases["driver-output-" + name] if s.command == "aggregate"]
            result = call.expect.fields
            self.assertEqual(result["events"][0]["command"].fields["cursor"], cursor)
            self.assertEqual(result["rows"], [])
            self.assertIs(result["success"], success)
        [entry] = [r for r in sources.rows("examples") if r["suite"] == "aggregate-let" and r["testIndex"] == 2]
        self.assertEqual(entry["assertions"], ["startedFields", "finalDocuments", "operationStatus"])
        with self.assertRaises(ValueError):
            examples.applicable({"runOnRequirements": [{"serverless": "require"}]})

    def test_unmodeled_options_do_not_mutate_either_namespace(self):
        o = example("invalid")
        for dest in ("source", "other", {"coll": "destination", "db": o.source.database, "timeseries": {}}):
            with self.assertRaises(Unsupported):
                o.run([{"$out": dest}])
        with self.assertRaises(Unsupported):
            o.run([{"$out": "destination"}], writeConcern={"w": True})
        self.assertEqual(len(o.steps), 1)
        self.assertFalse(o.destination.state.catalog.exists)
