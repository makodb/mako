import unittest

import contract
from mongo80 import aggregation, joins
from mongo80.join_cases import equality, orders, stock
from mongo80.terms import Bag, Long, Unsupported, Violation, check


def rows(step, field="firstBatch"):
    return step.expect.fields["cursor"].fields[field]


class JoinTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p.steps for p in contract.compile_plans("joins")}

    def test_left_join_nulls_arrays_and_overwrite(self):
        matched = rows(self.cases["join_equal"][2])
        self.assertEqual(len(matched), 5)
        for actual, expected in zip(matched, ((11, 12), (11, 12, 13), (), (14, 15), (14, 15)), strict=True):
            foreign = [d for d in stock() if d["_id"] in expected]
            check(actual["matches"], foreign[::-1], {})
            with self.assertRaises(Violation):
                check(actual["matches"], [*foreign, stock()[0]], {})
        self.assertEqual(orders()[0]["matches"], "old")
        self.assertEqual(rows(self.cases["join_equal"][-2])[0]["matches"], "old")

    def test_equality_precedes_pipeline_and_bindings_rebind_per_row(self):
        steps = self.cases["join_equal"]
        joined = rows(steps[3]) + rows(steps[4], "nextBatch")
        self.assertEqual([[d["_id"] for d in r["matches"]] for r in joined], [[12], [12, 13], [], [14], [14, 15]])
        limited = rows(steps[5])
        self.assertEqual([[d["_id"] for d in r["matches"]] for r in limited], [[11], [11], [], [14], [14]])
        for row in rows(steps[6]):
            self.assertEqual([m["_id"] for m in row["matches"]], [14, 12])

    def test_nested_and_command_variables_are_lexically_scoped(self):
        steps = self.cases["join_correlated"]
        by_row = rows(steps[2])
        self.assertEqual([len(r["matches"]) for r in by_row], [1, 0, 0, 2, 0])
        self.assertEqual(by_row[3]["matches"][0]["same"], [{"n": 2}])
        for r in rows(steps[3]):
            self.assertEqual(r["matches"], [{"n": 2}])
        inline = rows(self.cases["join_inline"][2])
        self.assertEqual([r["matches"][-1]["v"] for r in inline], [5, 4, 20, 8, 1])

    def test_union_membership_retains_duplicate_documents(self):
        steps = self.cases["join_union"]
        union = rows(steps[2])
        left = {"_id": 1, "x": 1}
        values = [left, {"_id": 3, "x": 8}, {"_id": 2, "x": 3}]
        self.assertIsInstance(union, Bag)
        check(union, [*values, left], {})
        with self.assertRaises(Violation):
            check(union, values, {})
        self.assertEqual(rows(steps[3]), [{"_id": 1, "n": 2}, {"_id": 3, "n": 1}])

    def test_source_validation_is_independent_of_cardinality(self):
        invalid = self.cases["join_prohibited"][2:-3]
        for key, count in (("join.namespace", 4), ("join.no_output", 4), ("documents.position", 2)):
            self.assertEqual(sum(key in s.rules for s in invalid), count)
        for step in invalid:
            check(step.expect, {"ok": 0}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        invalid = [{"$lookup": {"as": "a", "pipeline": [{"$match": {"x": 1}}]}}]
        self.assertEqual(joins.violation(invalid), "join.namespace")
        with self.assertRaises(Unsupported):
            aggregation.pipeline([], invalid, set())
        with self.assertRaises(Unsupported):
            aggregation.pipeline(orders(), [{"$lookup": equality("unstated")}], set())
        with self.assertRaises(Unsupported):
            aggregation.database([{"$documents": [3]}], set())

    def test_database_aggregate_is_an_int32_with_no_source_collection(self):
        for call in self.cases["driver-documents"]:
            [event] = call.expect.fields["events"]
            command = event["command"]
            self.assertIs(type(command.fields["aggregate"]), int)
            self.assertEqual(command.fields["aggregate"], 1)
            with self.assertRaises(Violation):
                check(command, {**command.fields, "aggregate": Long(1)}, {})
            self.assertEqual(call.expect.fields["rows"], [{"_id": 1, "n": 8}, {"_id": 2, "n": 4}])
        self.assertEqual(rows(self.cases["join_documents"][1]), [{"_id": 1, "sum": 13}])
