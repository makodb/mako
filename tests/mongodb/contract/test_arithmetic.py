"""Independent arithmetic anchors from the 8.0 manual and published release tests."""

from decimal import localcontext, ROUND_DOWN, Inexact
from itertools import product
import unittest

from mongo80 import arithmetic, arithmetic_cases as cases
from mongo80.decimal128 import parse, render
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Decimal128, Long, Millis, Violation, check


def evaluate(op, *args):
    return value({op: list(args)}, {}, set())


def rejection(code):
    return {"ok": 0, "code": code, "errmsg": "rejected"}


class Arithmetic(unittest.TestCase):
    def test_mixed_width_cross_product(self):
        widths = (int, Long, float, Decimal128)
        for op in cases.OPERATORS:
            plan = next(h for h in cases.histories() if h.name == "aggregate-widths_" + op[1:])
            rows = plan.steps[1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(len(rows), 32)
            for half in (rows[:16], rows[16:]):
                for (i, j), row in zip(product(range(4), repeat=2), half, strict=True):
                    width = max(i, j, 2 if op == "$divide" else 0)
                    self.assertIs(type(row["value"]), widths[width], (op, row))
        self.assertIs(type(evaluate("$add")), int)
        self.assertEqual(evaluate("$add"), 0)
        self.assertEqual(evaluate("$multiply"), 1)
        self.assertIs(type(evaluate("$add", Long(1))), Long)
        self.assertEqual(evaluate("$add", 2.0**58, 1.0, -(2.0**58)), 0.0)
        self.assertEqual(evaluate("$add", 2.0**58, -(2.0**58), 1.0), 1.0)

    def test_decimal_constructor_uses_release_precision(self):
        for source, expected in ((1.0, "1.00000000000000"), (-1.0, "-1.00000000000000"),
                                 (0.1 / 10, "0.0100000000000000"), (0.0127, "0.0127000000000000"),
                                 (1234567890.12709, "1234567890.12709"), (2.0**1000, "1.07150860718627E+301")):
            self.assertEqual(arithmetic.encode(arithmetic.decimal(source)), parse(expected))
        self.assertEqual(evaluate("$multiply", 12.5, parse("2.5")), parse("31.25000000000000"))
        self.assertEqual(evaluate("$multiply", parse("12.5"), 2.5), parse("31.250000000000000"))
        self.assertEqual(evaluate("$divide", 12.5, parse("2.5")), parse("5.000000000000"))
        self.assertEqual(evaluate("$divide", parse("12.5"), 2.5), parse("5"))

    def test_context_cannot_change_quantum_operation_or_flags(self):
        with localcontext() as ctx:
            ctx.prec = 3
            ctx.rounding = ROUND_DOWN
            ctx.traps[Inexact] = True
            ctx.clear_flags()
            for op, left, right, expected in (
                    ("$divide", "25.05E20", "-50.5218E19", "-4.958255644098191275845278671781290"),
                    ("$divide", "1.00", "2.000", "0.5"),
                    ("$divide", "2", "3", "0." + "6" * 33 + "7"),
                    ("$subtract", "10000.12345", "10.1234", "9990.00005"),
                    ("$multiply", "12.5", "2.50", "31.250"),
                    ("$add", "1.00", "2.5", "3.50")):
                self.assertEqual(evaluate(op, parse(left), parse(right)), parse(expected))
            self.assertFalse(any(ctx.flags.values()))
        for wrong in (parse("3.5"), 3.5, "3.50"):
            with self.assertRaises(Violation):
                check(parse("3.50"), wrong, {})

    def test_overflow_and_subnormal_boundaries(self):
        maximum = Long(2**63 - 1)
        minimum = Long(-(2**63))
        check(evaluate("$subtract", -1, maximum), minimum, {})
        check(evaluate("$subtract", 0, minimum), 2.0**63, {})
        check(evaluate("$subtract", minimum, maximum), -(2.0**64), {})
        check(evaluate("$multiply", 2_000_000_000, -2_000_000_000), Long(-4_000_000_000_000_000_000), {})
        for sign in ("", "-"):
            limit = parse(sign + cases.MAX_DECIMAL)
            self.assertEqual(render(evaluate("$add", limit, limit)), sign + "Infinity")
            self.assertEqual(render(evaluate("$multiply", limit, 2)), sign + "Infinity")
            self.assertEqual(evaluate("$divide", parse(sign + "1E-6176"), 2), parse(sign + "0E-6176"))
        for plan in cases.boundaries():
            batch = plan.steps[1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["value"] for r in batch[-4:]],
                             [float("inf"), parse("Infinity"), float("-inf"), parse("-Infinity")])

    def test_different_half_ties_and_date_position(self):
        date = Millis(20)
        for sign in (-1, 1):
            for offset, k in ((0.5 * sign, 1), (2.5 * sign, 3),
                              (parse(str(0.5 * sign)), 0), (parse(str(2.5 * sign)), 2)):
                self.assertEqual(evaluate("$add", offset, date), Millis(20 + k * sign))
                self.assertEqual(evaluate("$subtract", date, offset), Millis(20 - k * sign))
        self.assertEqual(evaluate("$add", 1.5, 1.6, date, 1.5, 1.5), Millis(27))
        self.assertEqual(evaluate("$add", date, 1.5, 1.6, 1.5, 1.5), Millis(28))
        self.assertEqual(evaluate("$add", 1.5, 1.6, 1.5, 1.5, date), Millis(26))
        check(evaluate("$subtract", date, date), Long(0), {})
        for op, x, y in (("$add", date, Long(2**63 - 1)), ("$subtract", date, Long(-(2**63))),
                         ("$subtract", date, parse("NaN")), ("$add", date, 2.0**63)):
            with self.assertRaises(ExpressionFailure) as exc:
                evaluate(op, x, y)
            self.assertEqual(exc.exception.code, 15)

    def test_exact_code_alternatives_and_null_priority(self):
        plans = {p.name: p for p in cases.histories()}
        plan = plans["aggregate-arithmetic_wrong_types"]
        allowed = [(16554, 14), (16555, 14), (16609, 14), (16556, 14), (16609, 14), (16555, 14), (16612,)]
        for step, options in zip(plan.steps[1:-1], allowed, strict=True):
            for code in options:
                check(step.expect, rejection(code), {})
            for code in {2, 14, 16554, 16555, 16556, 16609, 16612} - set(options):
                with self.assertRaises(Violation):
                    check(step.expect, rejection(code), {})
        for z in (0, Long(0), -0.0, parse("-0.00")):
            self.assertIsNone(evaluate("$divide", None, z))
            with self.assertRaises(ExpressionFailure) as exc:
                evaluate("$divide", 1, z)
            self.assertEqual(exc.exception.code, (16608, 2))
        for step in plans["aggregate-arithmetic_divide_zero"].steps[1:-1]:
            for code in (2, 16608):
                check(step.expect, rejection(code), {})
            with self.assertRaises(Violation):
                check(step.expect, rejection(14), {})
        for p in plans.values():
            self.assertEqual(p.steps[0].request["documents"], p.steps[-1].expect.fields["cursor"].fields["firstBatch"])
