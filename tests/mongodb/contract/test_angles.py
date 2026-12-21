import math
import unittest

import contract
from mongo80 import angle_cases as cases, angles
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Unsupported, Violation, check


def evaluate(expr):
    return value(expr, {}, set())


class AngleTests(unittest.TestCase):
    def test_special_values_and_null_precedence(self):
        for name in angles.OPS:
            for x in ("$missing", None):
                self.assertIsNone(evaluate(cases.apply(x, name)))
            expected = evaluate(cases.apply(math.nan, name))
            check(expected, float("nan"), {})
            for wrong in (None, 0.0, math.inf, "NaN"):
                with self.assertRaises(Violation):
                    check(expected, wrong, {})
        for pair in ([math.nan, None], [None, math.nan]):
            self.assertIsNone(evaluate({"$atan2": pair}))
        for x in (-1, 1):
            self.assertEqual(evaluate({"$atanh": x}), x * math.inf)
            self.assertEqual(evaluate({"$tanh": x * math.inf}), float(x))

    def test_reference_angles_and_quadrants(self):
        for name, args, want in (("degreesToRadians", 90, 1.5708), ("radiansToDegrees", 1, 57.2958),
                                 ("atan2", [1, -1], 2.3562), ("atan2", [-1, -1], -2.3562),
                                 ("sin", 0.5, 0.4794), ("acos", 0.5, 1.0472), ("atanh", 0.5, 0.5493)):
            expected = evaluate({"$round": [{"$" + name: args}, 4]})
            check(expected, want, {})
            with self.assertRaises(Violation):
                check(expected, want + 0.00001, {})
        result = pipeline(cases.docs(0), cases.anchor(), set())[0]
        for op in angles.OPS:
            self.assertIs(type(result[op[1:]]), float)
            with self.assertRaises(Violation):
                check(result[op[1:]], int(result[op[1:]]), {})

    def test_domain_errors_and_precision_limits(self):
        for op in angles.OPS:
            with self.assertRaisesRegex(ExpressionFailure, "angle.type"):
                evaluate(cases.apply("bad", op))
        for op in ("$acos", "$asin", "$atanh"):
            with self.assertRaisesRegex(ExpressionFailure, "angle.interval"):
                evaluate({op: 1.5})
        with self.assertRaisesRegex(ExpressionFailure, "angle.acosh"):
            evaluate({"$acosh": 0})
        with self.assertRaises(Unsupported):
            evaluate({"$cos": 0.75})
        with self.assertRaises(Unsupported):
            evaluate({"$round": [{"$tan": math.pi / 2}, 3]})
