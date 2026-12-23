import unittest

import contract
import sources
from mongo80 import quantiles, quantile_cases as cases
from mongo80.aggregation import pipeline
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

    def test_approximate_and_interpolation_domains_stay_distinct(self):
        with self.assertRaisesRegex(Unsupported, "nonconstant"):
            pipeline(cases.samples(), cases.grouped(), set())
        for values in ([], ["not numeric"], [1, 2], [1, 2, 3, 4]):
            with self.assertRaises(Unsupported):
                quantiles.calculate("$median", [0.5], values)
        check(quantiles.calculate("$median", [0.5], [4, 4], approximate=True), 4, {})
        groups = pipeline(cases.constants(), cases.grouped(), set())
        for entry, x in zip(groups, [5, -3, 2.5], strict=True):
            check(entry["quantiles"], [x] * 4, {})
        frame = pipeline(cases.samples(), cases.window(), set())
        check(frame[0]["quantiles"], [4, 0, 3, 7, 1, 3], {})
        check(frame[2]["center"], 15, {})
