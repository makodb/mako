from dataclasses import replace
import unittest

import contract
from mongo80 import partition_reduce as reduce, query
from mongo80.terms import Long, Unsupported, Violation, check


class PartitionResultTests(unittest.TestCase):
    def test_absence_empty_array_and_explicit_null(self):
        rules = set()
        rows = [{}, {"tags": []}, {"tags": None}, {"tags": [None, "x", "x"]}]
        self.assertEqual(query.distinct(rows, "tags", None, rules), [None, "x"])
        self.assertIn("read.distinct_missing", rules)
        with self.assertRaises(Unsupported):
            query.distinct(rows, "tags.child", None, set())
        tags = [s.expect.fields["values"] for s in reduce.history().steps if s.request.get("key") == "tags"]
        all_values, positive, missing = tags
        check(all_values, ["red", "green", None, "blue"], {})
        check(positive, ["red", None, "blue"], {})
        check(missing, [], {})
        for wrong in (["red", "green", "blue"], [None, None, "green", "red", "blue"]):
            with self.assertRaises(Violation):
                check(all_values, wrong, {})
        with self.assertRaises(Violation):
            check(missing, [None], {})

    def test_repeated_reads_after_flush_preserve_only_the_catalog_identifier(self):
        plan = reduce.history(reopen=True)
        boundary, = (s for s in plan.steps if s.reopen_before)
        self.assertEqual(boundary.preserve, ("partitionId",))
        ordinary = [s.expect for s in reduce.history().steps if s.command in ("count", "distinct")]
        repeated = [s.expect for s in plan.steps if s.command in ("count", "distinct")]
        self.assertEqual(repeated, ordinary * 2)
        self.assertEqual([s.fields["n"].value for s in ordinary[:6]], [3, 4, 0, 1, 1, 0])
        with self.assertRaises(ValueError):
            contract.validate([replace(plan, steps=tuple(replace(s, preserve=()) for s in plan.steps))],
                              contract.rulebook())

    def test_global_group_cardinality_and_sum(self):
        plan = reduce.history()
        rows = []
        for step in [s for s in plan.steps if "partition.reduce" in s.rules][:3]:
            batch = step.expect.fields["cursor"].fields
            rows.extend(batch.get("firstBatch", batch.get("nextBatch")))
        original = [d for s in plan.steps if s.command == "insert" for d in s.request["documents"]]
        self.assertEqual(len(rows), 7)
        self.assertEqual(sum(d["n"] for d in rows), len(original))
        self.assertEqual(sum(d["total"] for d in rows), sum(d["_id"] for d in original))
        self.assertEqual(rows, sorted(rows, key=lambda d: (-d["n"], d["_id"])))

    def test_c_count_uses_the_pipeline_even_for_an_empty_result(self):
        steps = [s for s in reduce.client().steps if "client.partition_count" in s.rules]
        self.assertEqual([s.expect.fields["count"] for s in steps], [2, 4, 0, 1, 1, 0])
        for step in steps:
            self.assertIs(type(step.expect.fields["count"]), Long)
            command = step.expect.fields["events"][0]["command"].fields
            self.assertIn("aggregate", command)
            self.assertNotIn("skip", command)
            self.assertEqual(command["pipeline"][-1], {"$group": {"_id": 1, "n": {"$sum": 1}}})
