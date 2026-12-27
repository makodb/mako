import unittest

import contract
import sources
from mongo80 import quantiles, quantile_cases as cases, quantile_ranks as ranks
from mongo80.aggregation import pipeline
from mongo80.decimal128 import parse
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Unsupported, Violation, check


class QuantileTests(unittest.TestCase):
    def test_every_published_score_array(self):
        examples = sources.rows("scores")
        self.assertEqual(len(examples), 5)
        for row in examples:
            operands = cases.operands("$scores", row["p"])
            check(value(operands["center"], row, set()), row["median"], {})
            check(value(operands["quantiles"], row, set()), row["percentiles"], {})

    def test_probability_order_multiplicity_and_input_selection(self):
        expected = value(cases.operands("$v")["quantiles"], {"v": [9, 2, 4, 8, 1, True, None, "x"]}, set())
        check(expected, [8, 1, 4, 9, 2, 4], {})
        for wrong in ([1, 2, 4, 4, 8, 9], [8, 1, 4, 9, 2], [8, 1, 4, 9, 2, True], 4, None):
            with self.assertRaises(Violation):
                check(expected, wrong, {})

    def test_required_method_and_probability_validation(self):
        for name in quantiles.OPS:
            for extra in ({}, {"method": "exact"}):
                with self.assertRaisesRegex(ExpressionFailure, "quantile.method"):
                    quantiles.probabilities(name, {"input": "$v", **extra})
        for extra in ({}, {"p": [-0.1]}, {"p": [1.001]}, {"p": ["0.25"]}):
            with self.assertRaisesRegex(ExpressionFailure, "quantile.probability"):
                quantiles.probabilities("$percentile", {"input": "$v", "method": "approximate", **extra})

    def test_constant_endpoints_include_nonpositive_values(self):
        for x in (0, -3, -0.25, 7):
            answer = quantiles.calculate("$percentile", [1, 0], [x, None, x], approximate=True)
            check(answer, [x, x], {})
            with self.assertRaises(Violation):
                check(answer, [x + 1, x], {})
        plans = contract.compile_plans("quantiles")
        keys = {r for h in plans for s in h.steps for r in s.rules}
        self.assertTrue({"quantile.maximum", "client.quantile_maximum"} <= keys)
        for x in (0, -5, 27):
            ends = quantiles.calculate("$percentile", [1, 0, 1], [x, -27, -6], approximate=True)
            check(ends, [x, -27, x], {})
            with self.assertRaises(Violation):
                check(ends, [2.2250738585072014e-308, -27, x], {})

    def test_no_general_tdigest_error_bound(self):
        for n in (33, 200, 401):
            with self.assertRaisesRegex(Unsupported, "compressed"):
                quantiles.calculate("$median", [0.5], list(range(n)), approximate=True)
        with self.assertRaisesRegex(Unsupported, "compressed"):
            quantiles.calculate("$percentile", [0.9], list(range(401)), approximate=True)
        check(quantiles.calculate("$median", [0.5], [4, 4], approximate=True), 4, {})
        groups = pipeline(cases.constants(), cases.grouped(), set())
        for entry, x in zip(groups, [5, -3, 2.5], strict=True):
            check(entry["quantiles"], [x] * 4, {})
        frame = pipeline(cases.samples(), cases.window(), set())
        check(frame[0]["quantiles"], [4, 0, 3, 7, 1, 3], {})
        check(frame[2]["center"], 15, {})

    def test_discrete_lower_middle_and_rank_boundaries(self):
        for n in range(1, 101):
            items = list(reversed(range(1, n + 1)))
            answer = quantiles.calculate("$median", [0.5], items)
            check(answer, (n + 1) // 2, {})
            if n % 2 == 0:
                for wrong in (n // 2 + 1, (n + 1) / 2):
                    with self.assertRaises(Violation):
                        check(answer, wrong, {})
        check(quantiles.calculate("$percentile", ranks.EDGE, items), [100, 1, 1, 10, 50, 90, 99, 100], {})
        order = [0.5, 0.5000000000000001, 0.49999999999999994, 0.5]
        check(quantiles.calculate("$percentile", order, [2, 1]), [1, 2, 1, 1], {})

    def test_scalar_array_and_accumulator_have_distinct_domains(self):
        agg = pipeline(ranks.mixed(), cases.grouped(ranks.RANKS), set())
        for g, median in zip(agg, [1, 0, None, 5, 3.5], strict=True):
            check(g["center"], median, {})
        check(agg[0]["quantiles"], [2, 1, 1, 1, 2, 1], {})
        check(agg[2]["quantiles"], [None] * 6, {})
        self.assertEqual(pipeline([], cases.grouped(), set()), [])
        spec = cases.operands("$v", [0.25, 0.5])["quantiles"]
        for row, expected in (({}, None), ({"v": []}, None), ({"v": -3}, -3), ({"v": [[2], 8]}, 8)):
            check(value(spec, row, set()), [expected, expected], {})
        check(quantiles.calculate("$median", [0.5], [[2, 3], [5, 6]], approximate=True), None, {})

    def test_nonfinite_inputs_and_exact_decimals(self):
        nums = [float("-inf"), -3, parse("0.5"), parse("NaN"), float("nan"), float("inf")]
        answer = quantiles.calculate("$percentile", [1, 0, 0.75, 0.5], nums)
        check(answer, [float("inf"), float("-inf"), 0.5, -3], {})
        with self.assertRaises(Violation):
            check(answer, [float("inf"), float("-inf"), -3, 0.5], {})
        with self.assertRaises(Unsupported):
            quantiles.calculate("$median", [0.5], [parse("0.1")])

    def test_command_constants_do_not_read_input_rows(self):
        opts = {"ps": [0.1, 0.5], "high": 0.9}
        p = {"$concatArrays": ["$$ps", ["$$high"]]}
        result = pipeline(ranks.mixed(), cases.grouped(p), set(), let=opts)
        check(result[0]["quantiles"], [1, 1, 2], {})
        for expr in ("$v", ["$v"], "$$ROOT.v", "$$CURRENT.v", {"$concatArrays": [["$v"], [0.5]]}):
            with self.assertRaisesRegex(ExpressionFailure, "quantile.constant"):
                pipeline(ranks.mixed(), cases.grouped(expr), set())
        for expr in (None, False, 0.5, [True], [float("inf")], [float("nan")], [parse("NaN")],
                     {"$literal": ["$v"]}):
            with self.assertRaisesRegex(ExpressionFailure, "quantile.probability"):
                pipeline(ranks.mixed(), cases.grouped("$$ps"), set(), let={"ps": expr})

    def test_invalid_specs_and_window_diagnostics(self):
        for label, arg in ranks.invalid():
            for role, pipe in ranks.cases(arg):
                with self.subTest(label=label, role=role), self.assertRaises(ExpressionFailure) as failure:
                    pipeline(ranks.parts([0.25, 0.5]), pipe, set())
                if role == "window":
                    for key, code in (("median_object", 7436100), ("percentile_object", 7429703),
                                      ("median_extra", 40415), ("median_p", 40415), ("median_input", 40414),
                                      ("missing_p", 40414), ("percentile_bool", 14), ("median_discrete", 2)):
                        if key == label:
                            self.assertEqual(failure.exception.code, code)

    def test_frame_contents_distinguish_array_of_nulls_from_null(self):
        frame = pipeline(ranks.parts([6, 3, 8]), ranks.window([0.5, 0.9], [-1, 0]), set())
        check(frame[1]["quantiles"], [3, 6], {})
        check(frame[2]["quantiles"], [3, 8], {})
        probes = [h.steps[1] for h in ranks.histories() if h.steps[1].review]
        self.assertEqual(len(probes), 2)
        for step in probes:
            public = step.review.expect.fields["cursor"].fields["firstBatch"][0]
            release = step.expect.fields["cursor"].fields["firstBatch"][0]
            self.assertEqual(release["quantiles"], [None, None])
            self.assertIsNone(public["quantiles"])
            self.assertIsNone(release["center"])
            with self.assertRaises(Violation):
                check(release, public, {})

    def test_driver_group_keeps_rank_order_and_required_getmore(self):
        call = next(p.steps[-1] for p in ranks.clients() if p.name == "driver-ranks_group_variable")
        body = call.expect.fields
        self.assertEqual([e["name"] for e in body["events"]], ["aggregate", "getMore", "getMore"])
        self.assertEqual(body["events"][0]["command"].fields["let"], {"ranks": ranks.RANKS})
        check(body["rows"][0]["quantiles"], [2, 1, 1, 1, 2, 1], {})
        check(body["rows"][2]["quantiles"], [None] * 6, {})
