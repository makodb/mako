import datetime
import unittest

import contract
import sources
from mongo80 import calendar as cal, calendar_cases
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Long, Millis, ObjectId, Timestamp, Unsupported, Violation, check
from mongo80.writes import validate


class CalendarTests(unittest.TestCase):
    def test_transition_days_in_four_hundred_years(self):
        epoch = datetime.date(1970, 1, 1)
        for year in range(1800, 2200):
            first = datetime.date(year, 1, 1)
            for offset in (-3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 58, 59, 60, 364):
                day = first + datetime.timedelta(days=offset)
                ms = ((day - epoch).days + 1) * cal.DAY - 1
                civil = cal.civil(ms)
                self.assertEqual(civil.instant().value, ms)
                parts = civil.components()
                self.assertEqual((civil.year, civil.month, civil.day), (day.year, day.month, day.day))
                self.assertEqual((parts["isoWeekYear"], parts["isoWeek"], parts["isoDayOfWeek"]),
                                 tuple(day.isocalendar()))
                self.assertEqual(parts["week"], int(day.strftime("%U")))
                self.assertEqual(parts["dayOfWeek"], int(day.strftime("%w")) + 1)
                self.assertEqual(parts["dayOfYear"], day.timetuple().tm_yday)

    def test_published_identifier_vectors_and_nonzero_suffix(self):
        rows = sources.rows("oid_times")
        self.assertEqual([row["milliseconds"] // 1000 for row in rows], [0, 2**31-1, 2**31, 2**32-1])
        for row in rows:
            oid = bytes.fromhex(row["objectId"])
            for tail in (bytes(8), b"\xff" * 8):
                data = {"v": ObjectId(oid[:4] + tail)}
                rules = set()
                date = value({"$toDate": "$v"}, data, rules)
                check(Millis(row["milliseconds"]), date, {})
                check(value({"$year": "$v"}, data, set()), int(row["utc"][:4]), {})
                self.assertEqual("calendar.unsigned" in rules, oid[0] >= 128)
                if oid[0] >= 128:
                    with self.assertRaises(Violation):
                        check(date, Millis(row["milliseconds"] - (2**32 * 1000)), {})

    def test_timestamps_use_unsigned_halves_and_ignore_increment_for_date(self):
        for row in calendar_cases.stamps():
            raw = row["v"].value
            check(Long(raw >> 32), value({"$tsSecond": "$v"}, row, set()), {})
            check(Long(raw & 0xffffffff), value({"$tsIncrement": "$v"}, row, set()), {})
            check(Millis((raw >> 32) * 1000), value({"$toDate": "$v"}, row, set()), {})
        with self.assertRaises(Unsupported):
            validate(Timestamp(0))
        for op in cal.CLOCK:
            self.assertIsNone(value({op: "$v"}, {}, set()))
            self.assertIsNone(value({op: None}, {}, set()))
            with self.assertRaises(ExpressionFailure):
                value({op: "$v"}, {"v": Millis(0)}, set())

    def test_utc_millis_and_offsets(self):
        self.assertEqual(cal.civil(-1).utc_text(), "1969-12-31T23:59:59.999Z")
        self.assertEqual(cal.parse_text("1969-12-31T23:59:59.999Z"), Millis(-1))
        self.assertEqual(cal.parse_text("1970-01-01T05:30:00+0530"), Millis(0))
        self.assertEqual(cal.parse_text("2018-03-20 11:00:06 +0500"), cal.Civil(2018, 3, 20, 6, 0, 6).instant())
        for zone, shift in (("-01", -60), ("-0530", -330), ("+04:45", 285), ("GMT", 0)):
            self.assertEqual(cal.offset_minutes(zone), shift)
            self.assertEqual(cal.civil(0, shift).instant(shift), Millis(0))
        for bad in ("+5", "+01:60", "UTC+09", "+1430", "UTC-3", "x1200"):
            with self.assertRaises(Unsupported):
                cal.offset_minutes(bad)

    def test_date_literals_cannot_replace_date_expressions(self):
        for op in cal.TIME | cal.DATES | cal.ISO:
            with self.assertRaisesRegex(ExpressionFailure, "calendar.string"):
                value({op: "2018-03-20"}, {}, set())
        check(value({"$year": {"$toDate": "2018-03-20"}}, {}, set()), 2018, {})
        with self.assertRaises(ExpressionFailure):
            value({"$toDate": "Friday"}, {}, set())
        with self.assertRaises(Unsupported):
            cal.Civil(1900, 2, 29).instant()

    def test_integer_fields_allow_either_width_and_timestamp_parts_require_long(self):
        for op in cal.ISO | cal.TIME | cal.DATES:
            expected = value({op: "$v"}, {"v": Millis(0)}, set())
            check(expected, expected.value, {})
            check(expected, Long(expected.value), {})
            for wrong in (float(expected.value), True, None, expected.value + 1):
                with self.assertRaises(Violation):
                    check(expected, wrong, {})
        with self.assertRaises(Violation):
            check(value({"$tsSecond": "$v"}, {"v": Timestamp(1)}, set()), 0, {})
