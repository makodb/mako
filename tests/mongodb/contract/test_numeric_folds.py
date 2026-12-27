"""Numeric partition membership, type transitions and exact accumulator values."""

import unittest

from mongo80 import numeric_fold_cases as cases
from mongo80.decimal128 import parse
from mongo80.reductions import reduce_values
from mongo80.terms import DecimalResult, Long, Unsupported, Violation, check, same_pattern


class NumericFolds(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {p.name.removeprefix("aggregate-fold_"): p.steps[1].expect.fields["cursor"].fields["firstBatch"]
                    for p in cases.histories()}

    def test_raw_and_c_results_share_order_and_types(self):
        client = {p.name.removeprefix("driver-fold_"): p.steps[1].expect.fields["rows"] for p in cases.clients()}
        self.assertEqual(len(client), 12)
        self.assertTrue(same_pattern(client, self.rows))
        self.assertTrue(same_pattern(self.rows["array"], self.rows["accumulate"]))

    def test_partition_membership_and_running_sum(self):
        groups = self.rows["classes"]
        members = [[18], [19, 20], [14, 15, 16], [9], [8, 10], [0, 2, 4, 6], [1, 3, 5, 7], [11, 13], [12], [17]]
        self.assertEqual([row["ids"] for row in groups], members)
        self.assertEqual(len(self.rows["partition"]), 21)
        for group, ids in zip(groups, members):
            total = sum(i + 1 for i in ids)
            check(group["n"], len(ids), {})
            check(group["total"], total, {})
            for index in ids:
                row = self.rows["partition"][index]
                check(row["_id"], index, {})
                check(row["n"], len(ids), {})
                check(row["total"], total, {})
                check(row["prefix"], sum(i + 1 for i in ids if i <= index), {})
        for label in (24, Long(24), 24.0, parse("24")):
            check(groups[5]["_id"], label, {})
        for other in (parse("24.00"), 42, None, True):
            with self.assertRaises(Violation):
                check(groups[5]["_id"], other, {})

    def test_decimal_value_only_in_selected_results(self):
        term = DecimalResult(parse("3.50"))
        check(term, parse("3.5"), {})
        with self.assertRaises(Violation):
            check(parse("3.50"), parse("3.5"), {})
        for other in (3.5, 3, Long(3), parse("3.50001"), parse("NaN")):
            with self.assertRaises(Violation):
                check(term, other, {})

    def test_precision_and_large_integral_subtotals(self):
        rows = self.rows["array"]
        for row, expected in zip(rows, ["10.10", "30", "5", "40.1"]):
            check(row["total"], parse(expected), {})
        for row, expected in zip(rows[4:], ["-1234567890.1234567890", "1234567890123456789.012345678901234",
                                            "9999999999999999999999.99999999995", "1.8"]):
            check(row["mean"], parse(expected), {})
        check(rows[7]["total"], parse("3.6"), {})
        check(rows[8]["total"], 0, {})
        self.assertIsNone(rows[8]["mean"])
        check(rows[9]["mean"], parse("0." + 33 * "6" + "7"), {})
        for row, total in zip(rows[10:], [2**63, 2**64, -(2**63), -(2**64)]):
            check(row["total"], float(total), {})
            check(row["mean"], total / 2, {})

    def test_sliding_types_and_ignored_rows(self):
        rows = self.rows["sliding"]
        d = DecimalResult
        self.assertEqual([type(row["total"]) for row in rows],
                         [int, Long, float, d, d, int, int, int, int, int, Long, Long, int, d, d, float])
        for i, total, mean in [(9, 0, None), (11, Long(-(2**63)), -float(2**62)), (12, 2, 1.0),
                               (13, parse("3.125"), parse("1.5625")), (14, parse("1.375"), parse("0.6875")),
                               (15, 5.25, 2.625)]:
            check(rows[i]["total"], total, {})
            check(rows[i]["mean"], mean, {})

    def test_public_and_removable_predictions_cannot_cross_match(self):
        plans = [p for p in cases.histories() if p.steps[1].review]
        self.assertEqual(len(plans), 5)
        low = Long(-(2**63))
        for p, index, release, public in zip(plans, (5, 1, 1, 4, 4), (13, 13, low, low, low),
                                            (Long(13), Long(13), float(low), float(low), float(low)), strict=True):
            step = p.steps[1]
            a = step.expect.fields["cursor"].fields["firstBatch"][index]["total"]
            b = step.review.expect.fields["cursor"].fields["firstBatch"][index]["total"]
            check(a, release, {})
            check(b, public, {})
            with self.assertRaises(Violation):
                check(a, public, {})
            with self.assertRaises(Violation):
                check(b, release, {})

    def test_controls_keep_the_input_prefix_and_filter_after_windowing(self):
        self.assertTrue(same_pattern(self.rows["after"], self.rows["sliding"][12:]))
        controls = list(cases.controls())
        self.assertEqual(len(controls), 8)
        for p in controls:
            insert, setting, verify, explain, query, read = p.steps
            self.assertEqual({**explain.request["explain"], "$db": explain.request["$db"]}, query.request)
            self.assertTrue(same_pattern(query.expect.fields["cursor"].fields["firstBatch"],
                                         self.rows[p.name.removeprefix("aggregate-fold_").rsplit("_", 1)[0]]))
            self.assertEqual(query.review.rule, "window.promoted_size")

    def test_overflow_sign_and_type(self):
        rows = self.rows["overflow"]
        for i, sign in enumerate(("", "-")):
            binary, decimal = float(sign + "inf"), parse(sign + "Infinity")
            check(rows[i]["total"], binary, {})
            check(rows[i + 2]["total"], decimal, {})
            with self.assertRaises(Violation):
                check(rows[i + 2]["total"], binary, {})

    def test_unsupported_cases_fail_closed(self):
        for op, values in [("$sum", [parse("1"), 0.1]), ("$sum", [Long(2**63 - 1), 1, -2]),
                           ("$min", [parse("1"), parse("1.0")]), ("$max", [1.0, 1]),
                           ("$avg", [Long(2**53), 1, 0])]:
            with self.subTest(op=op, values=values), self.assertRaises(Unsupported):
                reduce_values(op, values)
