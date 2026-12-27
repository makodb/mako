"""Directed and nearest rounding on stored values with typed rejection checks."""

from dataclasses import replace
from decimal import Inexact, localcontext
import unittest

import run
from mongo80 import numeric, place_cases, stable_client
from mongo80.decimal128 import parse
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Binary, Decimal128, Long, Unsupported, Violation, check, same_pattern


class DecimalPlaces(unittest.TestCase):
    def test_manual_double_examples_and_decimal_controls(self):
        for name, x, scale, binary, decimal in (("$round", "0.05", 1, 0.1, "0.0"),
                                                ("$round", "0.15", 1, 0.1, "0.2"),
                                                ("$round", "2.675", 2, 2.67, "2.68"),
                                                ("$trunc", "4.56", 2, 4.55, "4.56"),
                                                ("$trunc", "0.3", 1, 0.2, "0.3")):
            for sign in ("", "-"):
                actual = numeric.rounded(name, float(sign + x), scale)
                check(actual, -binary if sign else binary, {})
                check(numeric.rounded(name, parse(sign + x), scale), parse(sign + decimal), {})
        check(numeric.rounded("$round", 4.625, parse("2.0")), 4.62, {})
        check(numeric.rounded("$round", -4.375, Long(2)), -4.38, {})

    def test_decimal_precision_is_local_and_encoding_sensitive(self):
        with localcontext() as context:
            context.prec = 2
            context.clear_flags()
            context.traps[Inexact] = True
            x = parse("1.298912343250054252245154325")
            check(numeric.rounded("$round", x, Long(20)), parse("1.29891234325005425225"), {})
            check(numeric.rounded("$trunc", x, 20.0), parse("1.29891234325005425224"), {})
            for name in ("$round", "$trunc"):
                expected = numeric.rounded(name, parse("1.298"), parse("100"))
                check(expected, parse("1.298" + "0" * 30), {})
                with self.assertRaises(Violation):
                    check(expected, parse("1.298"), {})
            check(numeric.rounded("$round", parse("99.95"), 1), parse("100.0"), {})
            check(numeric.rounded("$trunc", parse("23.298"), -1), parse("2E+1"), {})
            self.assertFalse(any(context.flags.values()))

    def test_integer_width_boundaries(self):
        for v, expected in ((2**31 - 1, Long(2147483650)), (-(2**31), Long(-2147483650)),
                            (Long(2**53 + 1), Long(9007199254740990)), (25, 20), (-15, -20)):
            check(numeric.rounded("$round", v, -1.0), expected, {})
        for v in (Long(2**63 - 2), Long(-(2**63))):
            with self.assertRaises(ExpressionFailure) as result:
                numeric.rounded("$round", v, -1)
            self.assertEqual(result.exception.code, (51080, 5155302))
            check(numeric.rounded("$trunc", v, -1), Long(9223372036854775800 * (-1 if v < 0 else 1)), {})

    def test_invalid_operand_position_and_nan_width(self):
        for p, code in ((Binary(b""), 16004), (10.5, 51082), (parse("1.4"), 51082),
                        (float("nan"), 31109), (parse("NaN"), 51082)):
            with self.assertRaises(ExpressionFailure) as result:
                numeric.rounded("$round", 1, p)
            self.assertEqual(result.exception.code, (code, 5155301))
        for p in (parse("101.0"), Long(-21), 101, -21.0):
            with self.assertRaises(ExpressionFailure) as result:
                numeric.rounded("$trunc", 1, p)
            self.assertEqual(result.exception.code, 51083)
        self.assertIsNone(value({"$trunc": [1, "$missing"]}, {}, set()))
        self.assertIsNone(value({"$round": [2.5, None]}, {}, set()))
        check(value({"$round": 2.5}, {}, set()), 2.0, {})

    def test_directed_rounding_and_nonfinite_inputs(self):
        for name in ("$round", "$trunc"):
            for x in (float("nan"), float("inf"), float("-inf"), parse("NaN"), parse("Infinity"),
                      parse("-Infinity")):
                check(numeric.rounded(name, x, 2), x, {})
        for name, x, expected in (("$floor", "-1.7", "-2"), ("$ceil", "-1.7", "-1"), ("$abs", "-1.70", "1.70")):
            check(numeric.directed(name, parse(x)), parse(expected), {})
        with self.assertRaises(Unsupported):
            numeric.directed("$abs", Long(-(2**63)))

    def test_remainder_width_sign_and_zero(self):
        types = (int, Long, float, Decimal128)
        values = (13, Long(13), 13.25, parse("13.25"))
        for i, x in enumerate(values):
            for j, y in enumerate((3, Long(3), 3.0, parse("3"))):
                self.assertIs(type(numeric.remainder(x, y)), types[max(i, j)])
        check(numeric.remainder(-13.25, -2), -1.25, {})
        check(numeric.remainder(13, Long(-3)), Long(1), {})
        check(numeric.remainder(Long(-(2**63)), -1), Long(0), {})
        check(numeric.remainder(parse("-13.25"), parse("-2.5")), parse("-0.75"), {})
        check(numeric.remainder(10, float("inf")), 10.0, {})
        check(numeric.remainder(float("inf"), 10), float("nan"), {})
        for y in (0, Long(0), -0.0, parse("-0.00")):
            with self.assertRaises(ExpressionFailure) as result:
                numeric.remainder(13, y)
            self.assertEqual(result.exception.code, (16610, 4848403))

    def test_only_the_exact_driver_readback_can_follow_a_rejected_result(self):
        for h in stable_client.ordinary(place_cases.clients()):
            self.assertTrue(run.independent_tail(h, 2))
            self.assertFalse(run.independent_tail(h, 1))
            first, query, read = h.steps
            altered = replace(read, request={**read.request, "filter": {"_id": 0}})
            self.assertFalse(run.independent_tail(replace(h, steps=(first, query, altered)), 2))

    def test_every_zero_divisor_is_independent_of_the_previous_error(self):
        plans = [p for p in place_cases.histories() if p.name.startswith("aggregate-modulus_")]
        self.assertEqual(len(plans), 2)
        for p in plans:
            self.assertFalse(run.independent_tail(p, 1))
            for i in range(2, len(p.steps)):
                self.assertTrue(run.independent_tail(p, i))
            altered = replace(p.steps[-2], request={**p.steps[-2].request, "pipeline": [{"$out": "other"}]})
            self.assertFalse(run.independent_tail(replace(p, steps=(*p.steps[:-2], altered, p.steps[-1])), 2))

    def test_command_and_cursor_predictions_and_error_codes(self):
        plans = list(place_cases.histories())
        clients = list(place_cases.clients())
        self.assertEqual(len(clients), 14)
        for command, driver in zip(plans[:len(clients)], clients, strict=True):
            batch = command.steps[1].expect.fields["cursor"].fields["firstBatch"]
            self.assertTrue(same_pattern(batch, driver.steps[1].expect.fields["rows"]))
            self.assertEqual(driver.steps[-1].command, "find")
        for h in plans[len(clients):]:
            self.assertEqual(h.steps[-1].command, "find")
            if h.steps[1].review:
                continue
            for s in h.steps[1:-1]:
                with self.assertRaises(Violation):
                    check(s.expect, {"ok": 0, "code": 2, "errmsg": "different rejection"}, {})
