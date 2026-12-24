import unittest

from mongo80 import numeric_cases
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Long, Millis, Unsupported, Violation, check


def compute(name, *args):
    return value({"$" + name: list(args)}, {}, set())


class NumericTests(unittest.TestCase):
    def test_promotion_is_visible_even_when_the_value_can_be_represented_narrowly(self):
        for expr, wanted, wrong in ((("add", Long(1), 2), Long(3), 3),
                                    (("multiply", 2**20, 2**15), Long(2**35), float(2**35)),
                                    (("subtract", -(2**31), 1), Long(-(2**31) - 1), -(2**31) - 1),
                                    (("add", Long(2**62), Long(2**62)), float(2**63), 2**63),
                                    (("divide", 4, 2), 2.0, 2), (("mod", 7, 2.0), 1.0, 1)):
            result = compute(*expr)
            check(result, wanted, {})
            with self.assertRaises(Violation):
                check(result, wrong, {})

    def test_millisecond_arithmetic(self):
        check(value({"$subtract": ["$a", "$b"]}, {"a": Millis(-1), "b": Millis(5)}, set()), Long(-6), {})
        check(value({"$add": [5, "$a", Long(2)]}, {"a": Millis(-4)}, set()), Millis(3), {})

    def test_remainder_has_dividend_sign(self):
        self.assertEqual(compute("mod", -13, 5), -3)
        self.assertEqual(compute("mod", -13, -5), -3)
        self.assertEqual(compute("mod", 13, -5), 3)
        self.assertEqual(compute("mod", 6.5, 3), 0.5)

    def test_halfway_ties_are_even_and_truncation_moves_toward_zero(self):
        for sign in (-1, 1):
            self.assertEqual(compute("round", sign * 10.5), sign * 10)
            self.assertEqual(compute("round", sign * 11.5), sign * 12)
            self.assertEqual(compute("round", sign * 4.25, 1), sign * 4.2)
            self.assertEqual(compute("round", sign * 35, -1), sign * 40)
            self.assertEqual(compute("trunc", sign * 35, -1), sign * 30)
            self.assertEqual(compute("trunc", sign * 4.75, 1), sign * 4.7)
            self.assertIs(type(compute("round", Long(sign * 25), -1)), Long)

    def test_invalid_domains_do_not_mask_unsupported_cases(self):
        for expression in (("sqrt", -1), ("pow", 0, -1), ("round", "3"), ("trunc", 1, 101)):
            with self.assertRaises(ExpressionFailure):
                compute(*expression)
        for expression in (("sqrt", 2), ("ln", 2), ("log", 5, 2), ("abs", Long(-(2**63)))):
            with self.assertRaises(Unsupported):
                compute(*expression)
        self.assertIsNone(compute("sqrt", None))
        self.assertIsNone(compute("log", "$absent", 2))
        self.assertIs(type(compute("sqrt", 4)), float)

    def test_invalid_commands_leave_source_history_intact(self):
        errors = next(p for p in numeric_cases.histories() if p.name == "aggregate-invalid_arithmetic")
        for step in errors.steps[1:-1]:
            rejection = {"ok": 0, "code": 51081 if "numeric.operand" in step.rules else 2, "errmsg": "invalid"}
            if step.review:
                check(step.review.expect, rejection, {})
                with self.assertRaises(Violation):
                    check(step.expect, rejection, {})
            else:
                check(step.expect, rejection, {})
        self.assertEqual(errors.steps[-1].command, "find")

    def test_both_operators_have_inclusive_precision_limits(self):
        for op in ("round", "trunc"):
            for place in (-21, 101, Long(-21), Long(101)):
                with self.assertRaisesRegex(ExpressionFailure, "numeric.outside") as caught:
                    compute(op, 7, place)
                self.assertEqual(caught.exception.code, 51083)
            for n in (7, Long(7), 1.25):
                check(type(n)(0), compute(op, n, -20), {})
                check(n, compute(op, n, 100), {})
            self.assertEqual(compute(op, 7, -19), 0)
            self.assertEqual(compute(op, 7, 99), 7)
            self.assertEqual(compute(op, Long(7), 99), Long(7))
