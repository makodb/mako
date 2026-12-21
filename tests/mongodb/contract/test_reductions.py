import unittest

import contract
from mongo80.aggregation import pipeline
from mongo80.decimal128 import parse
from mongo80.expressions import MISSING, value
from mongo80.reduction_cases import grouped, groups, sliding, window
from mongo80.reductions import deviation, reduce_values
from mongo80.terms import Long, Millis, Unsupported, Violation, check


class ReductionTests(unittest.TestCase):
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
        for op in ("$sum", "$avg", "$stdDevPop", "$stdDevSamp"):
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
        self.assertNotIn("window.single_deviation", rules)
        self.assertTrue(all(row["one"] is None for row in result))
        result = pipeline(groups(), sliding(), rules)
        self.assertTrue({"window.empty", "window.single_deviation"} <= rules)
        self.assertIsNone(result[0]["prior"])
        check(result[1]["adjacent"], 2.0, {})
        with self.assertRaises(Violation):
            check(result[0]["adjacent"], 0, {})
