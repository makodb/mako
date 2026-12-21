import unittest

import contract
from mongo80.calendar import Civil, DAY
from mongo80.date_math import ANCHOR, UNITS, count, lower, shift, weekday
from mongo80.date_math_cases import diff, floor, move
from mongo80.decimal128 import parse
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Millis, ObjectId, Unsupported, Violation, check


class DateMathTests(unittest.TestCase):
    def test_negative_subseconds_preserve_milliseconds_across_epoch(self):
        for t in (-86400123, -1001, -999, -500, -1, 0, 1):
            for n in (-1, 0, 1):
                for op, amount in (("$dateAdd", n), ("$dateSubtract", -n)):
                    rules = set()
                    result = value(move(op, "second", amount), {"v": Millis(t)}, rules)
                    check(result, Millis(t + n * 1000), {})
                    self.assertEqual("date.pre_epoch" in rules, t < 0)
                    with self.assertRaises(Violation):
                        check(result, Millis(t + (n - 1) * 1000), {})

    def test_month_end_adjustments_apply_once(self):
        for a, unit, n, expected in (
            ((2020, 10, 31), "month", 1, (2020, 11, 30)),
            ((2021, 3, 31), "month", -1, (2021, 2, 28)),
            ((2020, 2, 29), "year", 1, (2021, 2, 28)),
            ((2020, 1, 31), "month", 2, (2020, 3, 31)),
            ((2020, 1, 31), "quarter", 1, (2020, 4, 30)),
            ((2000, 2, 29), "year", -100, (1900, 2, 28)),
        ):
            row = {"v": Civil(*a, 12, 10, 5, 999).instant()}
            for op, delta in (("$dateAdd", n), ("$dateSubtract", -n)):
                self.assertEqual(value(move(op, unit, delta), row, set()), Civil(*expected, 12, 10, 5, 999).instant())
        for n in (2.0, parse("2.000")):
            self.assertEqual(count(n), 2)
        for n in (0.5, parse("-2.00000000000000000000000001")):
            with self.assertRaisesRegex(ExpressionFailure, "date.amount"):
                count(n)

    def test_daylight_transition_in_both_directions(self):
        for op, day, other, hr in (("$dateAdd", 13, 14, 14), ("$dateSubtract", 14, 13, 16)):
            row = {"v": Civil(2021, 3, day, 15).instant()}
            day_shift = move(op, "day", timezone="America/New_York")
            elapsed = move(op, "hour", 24, timezone="America/New_York")
            self.assertEqual(value(day_shift, row, set()), Civil(2021, 3, other, hr).instant())
            self.assertEqual(value(elapsed, row, set()), Civil(2021, 3, other, 15).instant())
        with self.assertRaises(Unsupported):
            shift(0, "day", 1, "America/New_York", set())

    def test_counts_have_direction_and_aligned_boundaries(self):
        row = {"v": Millis(ANCHOR - 1), "end": Millis(ANCHOR)}
        for unit in UNITS:
            opts = dict(startOfWeek="sAT") if unit == "week" else {}
            check(value(diff(unit, **opts), row, set()), 1, {})
            check(value(diff(unit, "$end", "$v", **opts), row, set()), -1, {})
            with self.assertRaises(Violation):
                check(value(diff(unit, **opts), row, set()), 1.0, {})
        check(value(diff("week"), row, set()), 0, {})
        check(value(diff("year", timezone="+04:45"), row, set()), 0, {})

    def test_floor_selects_greatest_aligned_lower_bound_even_before_anchor(self):
        self.assertEqual(lower(ANCHOR - 1, "year", 6, 10, 0), Civil(1990, 1, 1).instant())
        self.assertEqual(lower(ANCHOR, "week", weekday("Monday"), 2, 0), Millis(ANCHOR - 12 * DAY))
        self.assertEqual(lower(0, "day", 6, 1, -330), Millis(-DAY + 330 * 60000))
        for size in (1, 2, 3, 10):
            for unit in UNITS[:-1]:
                for t in (ANCHOR - 1, ANCHOR, ANCHOR + 1, -1, 0, 1, 1_655_592_371_574):
                    start = lower(t, unit, 6, size, 0)
                    self.assertLessEqual(start.value, t)
                    self.assertLess(t, shift(start.value, unit, size, "UTC", set()).value)
                    self.assertEqual(start, lower(start.value, unit, 6, size, 0))
        for n in (-2, 0):
            with self.assertRaisesRegex(ExpressionFailure, "date.size"):
                value(floor("hour", binSize=n), {"v": Millis(0)}, set())

    def test_weekday_default_null_and_ignored(self):
        row = {"v": Millis(0)}
        self.assertEqual(value(floor("week"), row, set()), Civil(1969, 12, 28).instant())
        for expr in (None, "$missing"):
            self.assertIsNone(value(floor("week", startOfWeek=expr), row, set()))
            self.assertEqual(value(floor("hour", startOfWeek=expr), row, set()), Millis(0))
        with self.assertRaises(Unsupported):
            value(floor("millisecond"), row, set())

    def test_each_operator_uses_unsigned_objectid_seconds(self):
        row = {"v": ObjectId(bytes([255]) * 12), "end": Millis(0)}
        for expr, expected in ((move("$dateAdd", "second"), Millis(2**32 * 1000)),
                               (move("$dateSubtract", "second"), Millis((2**32 - 2) * 1000)),
                               (diff("second"), 1 - 2**32), (floor("day"), Civil(2106, 2, 7).instant())):
            rules = set()
            check(value(expr, row, rules), expected, {})
            self.assertIn("calendar.unsigned", rules)
