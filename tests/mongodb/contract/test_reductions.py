import unittest

import contract
from mongo80.aggregation import pipeline
from mongo80.decimal128 import parse
from mongo80.expressions import MISSING, value
from mongo80.reduction_cases import clients, engine_controls, grouped, groups, manual_rows, sliding, window
from mongo80.reductions import deviation, reduce_values
from mongo80.terms import Contains, Long, Millis, Unsupported, Violation, check, same_pattern


class ReductionTests(unittest.TestCase):
    def test_comparison_identity_includes_numeric_types_and_field_order(self):
        base = Contains({"rows": [{"_id": 1, "v": 0}]})
        self.assertTrue(same_pattern(base, Contains({"rows": [{"_id": 1, "v": 0}]})))
        for wrong in (Long(0), 0.0, False, None):
            self.assertFalse(same_pattern(base, Contains({"rows": [{"_id": 1, "v": wrong}]})))
        self.assertFalse(same_pattern(base, Contains({"rows": [{"v": 0, "_id": 1}]})))

    def test_array_and_list_have_different_operand_boundaries(self):
        row = {"a": [1, 6], "b": [2, 5]}
        for op, array, multiple in (("$sum", 7, 0), ("$avg", 3.5, None),
                                    ("$min", 1, row["a"]), ("$max", 6, row["b"]),
                                    ("$stdDevPop", 2.5, None)):
            check(value({op: "$a"}, row, set()), array, {})
            check(value({op: ["$a", "$b"]}, row, set()), multiple, {})
        check(value({"$sum": ["$a", Long(2), True, None]}, row, set()), Long(2), {})
        check(value({"$max": ["$missing", 2, "a", "$b"]}, row, set()), row["b"], {})
        for op in ("$min", "$max", "$avg", "$stdDevPop", "$stdDevSamp"):
            self.assertIsNone(reduce_values(op, [MISSING, None]))
        with self.assertRaises(Unsupported):
            value({"$max": ["$a"]}, row, set())

    def test_bson_types_and_extreme_widths(self):
        values = ["z", False, Long(-3), 4, "x", [1, 3], Millis(-5)]
        check(reduce_values("$min", values), Long(-3), {})
        check(reduce_values("$max", values), Millis(-5), {})
        check(reduce_values("$sum", [2**31 - 1, 1]), Long(2**31), {})
        with self.assertRaises(Unsupported):
            reduce_values("$max", [Long(1), 1])
        check(reduce_values("$sum", [parse("7.5"), 2]), parse("9.5"), {})
        check(reduce_values("$avg", [parse("7.5"), 2]), parse("4.75"), {})
        for op in ("$stdDevPop", "$stdDevSamp"):
            with self.assertRaises(Unsupported):
                reduce_values(op, [parse("7.5"), 2])

    def test_centered_squares_preserve_exact_large_offsets(self):
        for center in (0, 1.5, 2**42):
            for n in (0, 0.5, 2, 100):
                check(deviation([center-n, center+n], False), float(n), {})
                check(deviation([center-n, center, center+n], True), float(n), {})
        check(deviation([1], False), 0.0, {})
        self.assertIsNone(deviation([1], True))
        with self.assertRaises(Violation):
            check(deviation([1], False), 0, {})
        for seq, sample in (([1, 2], True), ([1, 2, 3], False)):
            with self.assertRaises(Unsupported):
                deviation(seq, sample)

    def test_group_and_window_are_separate_roles(self):
        rules = set()
        result = pipeline(groups(), grouped(), rules)
        check(result, [{"_id": n, "pop": pop, "sample": sample} for n, pop, sample in
                       ((1, 2.0, 1.0), (2, 0.5, 0.5), (3, 0.0, None), (4, None, None))], {})
        self.assertTrue({"acc.stddevpop", "acc.stddevsamp"} <= rules)
        self.assertNotIn("window.stddevpop", rules)
        rules.clear()
        result = pipeline(groups(), window(), rules)
        self.assertTrue({"window.stddevpop", "window.stddevsamp"} <= rules)
        self.assertNotIn("acc.stddevpop", rules)
        self.assertNotIn("window.removable_zero", rules)
        self.assertTrue(all(row["one"] is None for row in result))
        result = pipeline(groups(), sliding(), rules)
        self.assertTrue({"window.empty", "window.removable_zero"} <= rules)
        self.assertIsNone(result[0]["prior"])
        check(result[1]["adjacent"], 2.0, {})
        check(result[0]["adjacent"], 0, {})
        for wrong in (0.0, Long(0), None, False):
            with self.assertRaises(Violation):
                check(result[0]["adjacent"], wrong, {})

    def test_bounded_manual_result_differs_in_type_and_retains_get_more(self):
        call = next(p for p in clients() if p.name == "driver-bounded_deviation").steps[-1]
        self.assertIn("client.agg_batches", call.rules)
        check(call.review.expect, {"rows": manual_rows()}, {})
        with self.assertRaises(Violation):
            check(call.review.expect, {"rows": call.expect.fields["rows"]}, {})
        with self.assertRaises(Violation):
            check(call.expect.fields["rows"], manual_rows(), {})

    def test_engine_requires_the_executed_window_and_the_corresponding_row_count(self):
        classic, slot = engine_controls()
        for plan in (slot, classic):
            self.assertEqual([s.command for s in plan.steps],
                             ["insert", "setParameter", "getParameter", "explain", "aggregate", "find"])
            explained = plan.steps[3].request["explain"]
            self.assertEqual({**explained, "$db": plan.steps[3].request["$db"]}, plan.steps[4].request)
        n = len(groups())
        root = {"stage": "sort", "nReturned": n, "inputStage": {"stage": "window", "nReturned": n}}
        witness = slot.steps[3].expect
        stats = {"nReturned": n, "executionStages": root}
        check(witness, {"ok": 1, "executionStats": stats}, {})
        for bad in ({"stage": "window", "nReturned": n - 1},
                    {"stage": "scan", "nReturned": n, "rejectedPlans": [root]}):
            with self.assertRaises(Violation):
                check(witness, {"ok": 1, "executionStats": {**stats, "executionStages": bad}}, {})
        with self.assertRaises(Violation):
            check(classic.steps[3].expect, {"ok": 1, "executionStats": stats}, {})
