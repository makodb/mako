import datetime
import unittest

import contract
from mongo80 import calendar as cal, date_forms as forms
from mongo80.date_form_cases import build, parse, render, winter
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Long, Millis, Unsupported, Violation, check


class DateFormTests(unittest.TestCase):
    def test_400_years_of_iso_week_and_month_boundaries(self):
        epoch = datetime.date(1970, 1, 1)
        for year in range(1800, 2200):
            iso = datetime.date.fromisocalendar(year, 1, 1)
            march = datetime.date(year, 3, 1)
            for expr, day in ((build(isoWeekYear=year), iso),
                              (build(isoWeekYear=Long(year), isoWeek=0, isoDayOfWeek=7),
                               iso - datetime.timedelta(days=1)),
                              (build(year=year, month=3, day=0), march - datetime.timedelta(days=1)),
                              (build(year=year - 1, month=15), march)):
                self.assertEqual(value(expr, {}, set()), Millis((day - epoch).days * cal.DAY))

    def test_construction_zone_borrow_and_invalid_component_families(self):
        self.assertEqual(value(build(year=1970, hour=4, minute=45, millisecond=-1, timezone="+04:45"),
                               {}, set()), Millis(-1))
        for args in ({"year": 0}, {"isoWeekYear": 10000}, {"year": 10000}):
            with self.assertRaisesRegex(ExpressionFailure, "date.year"):
                value(build(**args), {}, set())
        for args in ({}, {"isoWeek": 1}, {"year": 2021, "isoDayOfWeek": 1}, {"month": 1, "isoWeekYear": 2022}):
            with self.assertRaisesRegex(ExpressionFailure, "date.family"):
                value(build(**args), {}, set())
        for args in ({"year": True}, {"year": 2021, "month": 0.5}, {"year": 2021, "months": 12}):
            with self.assertRaises(Unsupported):
                value(build(**args), {}, set())

    def test_published_format_example_and_literal_percent(self):
        row = winter()[0]
        for zone, expected in (("America/New_York", "19:31:22:000-0500 -300"), ("+04:30", "05:01:22:000+0430 270")):
            self.assertEqual(value(render(format="%H:%M:%S:%L%z %Z", timezone=zone), row, set()), expected)
        self.assertEqual(value(render(format="%Y-%m-%d %b %B %%"), row, set()), "1975-01-21 Jan January %")
        self.assertEqual(value(render(timezone="+04:30"), row, set()), "1975-01-21T05:01:22.000")
        self.assertEqual(value(render(), row, set()), "1975-01-21T00:31:22.000Z")
        for fmt, code in (("%", 18535), ("%x", 18536)):
            with self.assertRaisesRegex(ExpressionFailure, "date.output_syntax") as error:
                value(render(format=fmt), row, set())
            self.assertEqual(error.exception.code, code)
        with self.assertRaises(Unsupported):
            value(render(format="%Q"), row, set())
        with self.assertRaises(Unsupported):
            value(render(timezone="America/New_York"), {"v": Millis(0)}, set())

    def test_iso_and_local_fields_are_exact_and_exclusive(self):
        row = winter()[1]
        date = value({"$dateToParts": {"date": "$v", "iso8601": True}}, row, set())
        good = dict(isoWeekYear=2016, isoWeek=52, isoDayOfWeek=7, hour=1, minute=29, second=9, millisecond=123)
        check(date, good, {})
        for wrong in (dict(good, isoWeekYear=2017), dict(good, day=1), dict(good, isoWeek=52.0)):
            with self.assertRaises(Violation):
                check(date, wrong, {})
        self.assertEqual(value(render(format="%G-%V-%u/%j/%U/%w"), row, set()), "2016-52-7/001/01/1")
        check(value({"$dateToParts": {"date": "$v", "timezone": "America/New_York"}}, row, set()),
              dict(year=2016, month=12, day=31, hour=20, minute=29, second=9, millisecond=123), {})

    def test_parse_fallback_is_distinct_from_null_and_unsupported(self):
        text = "20177-02-09T03:35:02.055"
        arg = parse(onNull="unknown", onError="$v")
        self.assertEqual(value(arg, {"v": text}, set()), text)
        for row in ({}, {"v": None}):
            self.assertEqual(value(arg, row, set()), "unknown")
            self.assertIsNone(value(render(), row, set()))
        with self.assertRaisesRegex(ExpressionFailure, "date.parse"):
            value(parse(text), {}, set())
        with self.assertRaisesRegex(ExpressionFailure, "date.double_zone"):
            value(parse("2017-02-08T12:10:40.787Z", timezone="UTC"), {}, set())
        with self.assertRaises(Unsupported):
            value(arg, {"v": "unmodeled"}, set())
        for text, fmt in (("06-15-2018", "%m-%d-%Y"), ("15-06-2018", "%d-%m-%Y")):
            self.assertEqual(value(parse(text, format=fmt), {}, set()), cal.Civil(2018, 6, 15).instant())
        self.assertEqual(value(parse("oct 20 2020"), {}, set()), cal.Civil(2020, 10, 20).instant())
        self.assertEqual(value(parse("2017-02-08T12:10:40.787", timezone="America/New_York"), {}, set()),
                         winter()[2]["v"])
        for millis in (-1, 0, 1, 2**31 * 1000):
            utc = parse(render(), format=forms.DEFAULT + "Z")
            self.assertEqual(value(utc, {"v": Millis(millis)}, set()), Millis(millis))
