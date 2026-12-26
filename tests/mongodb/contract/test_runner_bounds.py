import unittest

from mongo80 import runner_bounds as bounds
from mongo80.terms import Decimal128, Long, NumericBound, Unsupported, Violation, check, same_pattern


class RunnerBounds(unittest.TestCase):
    def test_inclusive_flexible_numbers(self):
        for limit in (1, Long(1), 1.0):
            for op in ("$$lte", "$$gte"):
                pattern = bounds.criterion({op: limit})
                for value in (1, Long(1), 1.0):
                    check(pattern, value, {})
                check(pattern, 0.0 if op == "$$lte" else 1.1, {})
                wrong = 1.1 if op == "$$lte" else 0.0
                for actual in (wrong, True, False, "1", None, {}, [1], Decimal128(0), float("nan")):
                    with self.subTest(op=op, actual=actual):
                        with self.assertRaises(Violation):
                            check(pattern, actual, {})

    def test_no_loss_of_integer_precision(self):
        for sign, op, inverse in ((1, "$$gte", "$$lte"), (-1, "$$lte", "$$gte")):
            integer = Long(sign * (2**53 + 1))
            rounded = float(integer)
            check(NumericBound(op, rounded), integer, {})
            check(NumericBound(inverse, integer), rounded, {})
            with self.assertRaises(Violation):
                check(NumericBound(op, integer), rounded, {})
            with self.assertRaises(Violation):
                check(NumericBound(inverse, rounded), integer, {})

    def test_reject_unrecognized_or_ill_typed_limit(self):
        for bad in (None, {}, {"$$gte": 1, "$$lte": 1}, {"$gte": 1}, {"$$gte": "1"},
                    {"$$lte": True}, {"$$lte": Decimal128(0)}, {"$$gte": 2**31}):
            with self.assertRaises(Unsupported):
                bounds.criterion(bad)

    def test_check_both_literal_and_bound_on_identical_reads(self):
        plans = bounds.histories()
        self.assertEqual(len(plans), 10)
        for plan in plans:
            _, literal, bounded = plan.steps
            self.assertTrue(same_pattern(literal.request, bounded.request))
            original = literal.expect.fields["rows"]
            expected = bounded.expect.fields["rows"]
            check(expected, original, {})
            mutated = [dict(original[0], v=False), *original[1:]]
            with self.assertRaises(Violation):
                check(expected, mutated, {})
            self.assertNotEqual(literal.rules, bounded.rules)
