"""Empty string, nullable operands and order of validation."""

from dataclasses import replace
import unittest

import run
from mongo80 import aggregation, stable_client, text_cases, text_transform_cases
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Long, Undefined, Unsupported


def evaluate(name, args, **row):
    return value({"$" + name: args}, row, set())


class TextEdges(unittest.TestCase):
    def test_independent_readback_requires_the_exact_driver_search_schedule(self):
        plans = [p for p in stable_client.ordinary(text_cases.clients()) if p.name.startswith("driver-indexOf")]
        self.assertEqual(len(plans), 12)
        for p in plans:
            self.assertEqual([i for i in range(1, 4) if run.independent_tail(p, i)], [2])
            tail = replace(p.steps[-1], request={**p.steps[-1].request, "collection": "outside"})
            self.assertFalse(run.independent_tail(replace(p, steps=(*p.steps[:2], tail)), 2))

    def test_every_combination_of_missing_null_undefined_and_present_fields(self):
        _, rows, pipeline = next(text_transform_cases.replacement_cases())
        result = aggregation.pipeline(rows, pipeline, set())
        self.assertEqual(len(result), 4**3)
        self.assertEqual(result[0], {"_id": 1, "first": "axb", "every": "axx"})
        for i, row in enumerate(result[1:], 2):
            self.assertEqual(row, {"_id": i, "first": None, "every": None})

    def test_replace_never_rescans_and_empty_needles_include_edges(self):
        for value, token, sub, first, every in (
                ("", "", "s", "s", "s"), ("..", "", "xy", "xy..", "xy.xy.xy"),
                ("ab", "", "", "ab", "ab"), ("aa", "", "a", "aaa", "aaaaa"),
                ("ababa", "aba", "c", "cba", "cba"), ("..", ".", "..", "...", "...."),
                ("a\0b", "", "é", "éa\0b", "éaé\0ébé")):
            args = {"input": value, "find": token, "replacement": sub}
            self.assertEqual(evaluate("replaceOne", args), first)
            self.assertEqual(evaluate("replaceAll", args), every)
        with self.assertRaises(Unsupported):
            evaluate("replaceAll", {"input": "🚀", "find": "", "replacement": "+"})

    def test_missing_key_is_different_from_a_supplied_missing_path(self):
        args = {"input": "a", "find": "a", "replacement": "r"}
        for key in args:
            for op in ("replaceOne", "replaceAll"):
                self.assertIsNone(evaluate(op, {**args, key: "$absent"}))
                for bad in ([1, 2, 3], {k: v for k, v in args.items() if k != key}, {**args, "extra": True}):
                    with self.assertRaisesRegex(ExpressionFailure, "text.replace_shape"):
                        evaluate(op, bad)

    def test_replacement_type_failure_precedes_null_propagation(self):
        for op in ("replaceOne", "replaceAll"):
            for invalid in (3, "$obj", [1], {"x": 2}, 2.5):
                for i, key in enumerate(("input", "find", "replacement")):
                    args = {"input": None, "find": "$absent", "replacement": None, key: invalid}
                    with self.assertRaisesRegex(ExpressionFailure, "text.replace_type") as bad:
                        evaluate(op, args, obj={})
                    self.assertEqual(bad.exception.code, 51746 - i if op == "replaceOne" else None)
        for first, code in (("abc", 51745), (1.5, 51746)):
            with self.assertRaises(ExpressionFailure) as bad:
                evaluate("replaceOne", {"input": first, "find": [], "replacement": 2})
            self.assertEqual(bad.exception.code, code)

    def test_empty_intervals_obey_explicit_offsets_in_each_unit(self):
        for op, length in (("indexOfBytes", 6), ("indexOfCP", 3)):
            for start, end, expected in ((0, 0, 0), (1, 1, 1), (length, length, length), (1, 0, -1),
                                         (length + 1, length + 2, -1), (0, 9, 0)):
                self.assertEqual(evaluate(op, ["a🚀b", "", Long(start), float(end)]), expected)
            self.assertEqual(evaluate(op, ["a🚀b", "b", 0, length]), length - 1)
            self.assertEqual(evaluate(op, ["", ""]), 0)
            self.assertEqual(evaluate(op, ["", "", 3]), -1)

    def test_nullish_search_precedence_and_published_error_codes(self):
        for op, number in (("indexOfBytes", 40091), ("indexOfCP", 40093)):
            for v in (None, "$missing", "$undefined"):
                for arg in (None, 4, "$absent", "string"):
                    self.assertIsNone(evaluate(op, [v, arg], undefined=Undefined()))
            for args, code in (([1, "a"], number), (["a", None], number + 1), (["a", "$missing"], number + 1),
                               (["a", "a", 1.5], 40096), (["a", "a", 0, "0"], 40096),
                               (["a", "a", -1], 40097), (["a", "", 1, -1], 40097)):
                with self.assertRaises(ExpressionFailure) as failure:
                    evaluate(op, args)
                self.assertEqual(failure.exception.code, code)
