"""Distinguish query bounds, total order, stored encoding and uniqueness."""

from decimal import FloatOperation, Inexact, localcontext
from itertools import product
import unittest

from mongo80 import bson_types, numeric_order, numeric_order_cases as cases
from mongo80.decimal128 import parse
from mongo80.expressions import compare
from mongo80.predicate import equals, predicate
from mongo80.terms import Long, Unsupported, Violation, check, same_pattern


def selected(arg, values):
    test = predicate({"v": arg}, set())
    return [row["_id"] for row in values if test(row)]


def ids(step):
    return [row["_id"] for row in step.expect.fields["cursor"].fields["firstBatch"]]


class NumericOrder(unittest.TestCase):
    def test_nearby_values_hit_different_rows(self):
        docs = cases.ordinary()
        with localcontext() as ctx:
            ctx.prec = 1
            ctx.traps[Inexact] = True
            ctx.traps[FloatOperation] = True
            ctx.clear_flags()
            self.assertEqual(selected(5.01, docs), [5])
            self.assertEqual(selected(parse("5.01"), docs), [4, 6])
            self.assertEqual(selected(parse("0.1"), docs), [0])
            self.assertEqual(selected(0.1, docs), [1])
            self.assertEqual(selected({"$in": [parse("0.10"), Long(-1), 0.3]}, docs), [0, 2, 11, 12, 13, 14])
            self.assertEqual(selected(Long(cases.BIG), docs), [7, 9])
            self.assertEqual(selected(float(cases.BIG), docs), [8, 10])
            self.assertFalse(any(ctx.flags.values()))
        self.assertEqual(selected({"$lt": 0.1}, docs), [0, 11, 12, 13, 14, 15, 16, 17, 18, 19])
        self.assertEqual(selected({"$lt": parse("0.3")}, docs), [0, 1, 2, 11, 12, 13, 14, 15, 16, 17, 18, 19])

    def test_signed_zero_booleans_and_cohorts(self):
        zero = [0, Long(0), -0.0, 0.0, parse("-0.0000"), parse("0E+3")]
        for left, right in product(zero, repeat=2):
            self.assertTrue(equals(left, right))
            self.assertEqual(compare("$cmp", left, right), 0)
            self.assertFalse(equals(False, right))
            self.assertFalse(equals(left, True))
        self.assertTrue(equals({"x": [parse("7.00"), 5]}, {"x": [7.0, parse("5")]}))
        with self.assertRaises(Violation):
            check(parse("7.00"), parse("7"), {})
        with self.assertRaises(Unsupported):
            numeric_order.key(True)

    def test_total_order_and_nan_queries(self):
        rows = cases.special()
        self.assertEqual(selected({"$lt": 1}, rows), [0, 1, 2, 3])
        for v in (cases.DOUBLE_NAN, cases.NEGATIVE_NAN, parse("NaN"), cases.DECIMAL_NAN):
            for op in ("$eq", "$lte", "$gte"):
                self.assertEqual(selected({op: v}, rows), [7, 8, 9, 10])
            for op in ("$gt", "$lt"):
                self.assertEqual(selected({op: v}, rows), [])
            self.assertEqual(selected({"$in": [v, 0]}, rows), [3, 7, 8, 9, 10])
            self.assertEqual(compare("$cmp", v, float("-inf")), -1)
            self.assertTrue(compare("$eq", v, cases.DOUBLE_NAN))
        order = sorted(rows, key=lambda d: bson_types.comparison_key(d["v"]))
        self.assertEqual([r["_id"] for r in order], [11, 7, 8, 9, 10, 0, 1, 2, 3, 4, 5, 6, 12, 13])

    def test_scan_and_index_always_have_paired_observations(self):
        plans = list(cases.histories())[:4]
        self.assertEqual([p.name for p in plans], ["order_equal", "order_bounds", "order_limits", "order_special"])
        for p in plans:
            split = len(p.steps) // 2
            self.assertEqual(p.steps[split].command, "createIndexes")
            for scan, indexed in zip(p.steps[1:split], p.steps[split + 1:], strict=True):
                self.assertEqual(scan.request["hint"], {"$natural": 1})
                self.assertEqual(indexed.request["hint"], "values_1")
                self.assertEqual({**scan.request, "hint": "values_1"}, indexed.request)
                self.assertEqual(scan.expect, indexed.expect)
                self.assertIn("order.access", scan.rules)
                self.assertIn("order.access", indexed.rules)
        self.assertEqual(ids(plans[2].steps[-2]), [0, 1, 2, 3, 4, 6, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15])
        self.assertEqual(ids(plans[2].steps[-1]), [15, 14, 12, 13, 10, 11, 9, 8, 7, 5, 6, 2, 3, 4, 1, 0])

    def test_relations_follow_sign_even_between_bson_brackets(self):
        expr = next(h for h in cases.histories() if h.name == "aggregate-order_expression")
        results = expr.steps[1].expect.fields["cursor"].fields["firstBatch"]
        for doc, sign in zip(results, (1, -1, 0, -1, 0, 0, -1, -1, -1, 0, -1, 0, -1, 1, -1), strict=True):
            self.assertEqual(doc["cmp"], sign)
            for attr, expected in (("eq", sign == 0), ("ne", sign != 0), ("lt", sign < 0), ("lte", sign <= 0),
                                   ("gt", sign > 0), ("gte", sign >= 0)):
                self.assertIs(doc[attr], expected)

    def test_build_and_write_failures_do_not_share_a_reply_shape(self):
        build = cases.unique(True)
        check(build.steps[1].expect, {"ok": 0, "code": 11000, "errmsg": "duplicate"}, {})
        self.assertEqual(ids(build.steps[-1]), [0, 1, 2, 3, 4])
        writes = cases.unique(False)
        self.assertEqual(ids(writes.steps[-1]), [0, 3, 4, 5, 7, 9, 10, 11])
        error = {"index": 0, "code": 11000, "errmsg": "duplicate"}
        for key in (1, 2, 6, 8, 12, 13):
            expected = writes.steps[key + 2].expect
            check(expected, {"ok": 1, "n": 0, "writeErrors": [error]}, {})
            for wrong in ({"index": 1}, {"code": 14}):
                with self.assertRaises(Violation):
                    check(expected, {"ok": 1, "n": 0, "writeErrors": [{**error, **wrong}]}, {})
        self.assertFalse(same_pattern(build.steps[1].expect, writes.steps[-2].expect))
