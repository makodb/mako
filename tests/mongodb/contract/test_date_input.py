"""Reject ambiguous date grammars and distinguish text, layout and fallback failures."""

import datetime
import unittest

from mongo80 import calendar as cal, date_input_cases, expression_domains
from mongo80.date_form_cases import parse
from mongo80.expressions import ExpressionFailure, MISSING, value
from mongo80.terms import Millis, Undefined, Unsupported, Violation, check


def parsed(text, layout, **options):
    return value(parse(text, format=layout, **options), {}, set())


class DateInputTests(unittest.TestCase):
    def test_all_input_specifiers_have_executable_examples(self):
        formats = set()
        for plan in date_input_cases.histories():
            rows = plan.steps[0].request["documents"]
            for row in rows:
                if "layout" in row:
                    formats.add(row["layout"])
            project = plan.steps[1].request["pipeline"][-1]["$project"]
            for expr in project.values():
                pattern = expr["$dateFromString"].get("format", "")
                if not pattern.startswith("$"):
                    formats.add(pattern)
        used = {layout[i + 1] for layout in formats for i in range(len(layout) - 1)
                if layout[i] == "%" and (not i or layout[i-1] != "%")}
        self.assertEqual(used, set("bBdGHjLmMSuUVwYzZ%"))

    def test_each_layout_rejection_and_control_is_executable(self):
        trials = list(expression_domains.input_errors())
        self.assertEqual(len({label for label, *_ in trials}), 26)
        for label, good, bad, rule in trials:
            with self.subTest(label=label):
                self.assertIsInstance(value({"$dateFromString": good}, {}, set()), Millis)
                with self.assertRaises(ExpressionFailure) as failure:
                    value({"$dateFromString": bad}, {}, set())
                self.assertEqual(str(failure.exception), rule)
                self.assertEqual(failure.exception.code, {
                    "date.object": 40540, "date.unknown": 40541, "date.layout_type": 40684,
                    "date.invalid_code": 18536, "date.unterminated": 18535}.get(rule, 241))

    def test_catch_a_short_calendar_input_independently_of_later_week_fields(self):
        for suffix in ("", " %w", " %U"):
            rules = set()
            expr = parse("2018-01", format="%Y-%m-%d" + suffix, onError=7)
            self.assertEqual(value(expr, {}, rules), 7)
            self.assertEqual("date.input_week_label" in rules, bool(suffix))
        self.assertEqual(parsed("0201-07-04", "%Y-%m-%d"), cal.Civil(201, 7, 4).instant())

    def test_different_input_and_output_day_origins_cannot_both_match(self):
        step = date_input_cases.ordinal().steps[1]
        release = step.expect.fields["cursor"].fields["firstBatch"]
        public = step.review.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(step.review.rule, "date.ordinal_public")
        self.assertEqual(public[0]["result"], cal.Civil(2017, 1, 1).instant())
        self.assertEqual(release[1]["result"], cal.Civil(2017, 10, 30).instant())
        self.assertEqual(release[2]["result"], cal.Civil(2020, 2, 29).instant())
        for a, b in zip(release, public, strict=True):
            self.assertEqual(a["result"].value - b["result"].value, cal.DAY)
        for expected, wrong in ((release, public), (public, release)):
            with self.assertRaises(Violation):
                check(expected, wrong, {})

    def test_iso_and_sunday_year_edges_against_a_calendar(self):
        epoch = datetime.date(1970, 1, 1)
        for year in (1900, 1969, 1970, 1999, 2000, 2004, 2017, 2018, 2020, 2021, 2100):
            for day in range(-8, 10):
                date = datetime.date(year, 1, 1) + datetime.timedelta(days=day)
                expected = Millis((date - epoch).days * cal.DAY)
                iso, week, weekday = date.isocalendar()
                self.assertEqual(parsed(f"{iso}-W{week:02}-{weekday}", "%G-W%V-%u"), expected)
                self.assertEqual(parsed(date.strftime("%Y %U %w"), "%Y %U %w"), expected)
        self.assertEqual(parsed("2017-53", "%G-%V"), cal.Civil(2018, 1, 1).instant())
        self.assertEqual(parsed("2017", "%G"), cal.Civil(2017, 1, 2).instant())

    def test_literal_percent_clock_and_right_padded_fraction(self):
        self.assertEqual(parsed("2%29%2000", "%m%%%d%%%Y"), cal.Civil(2000, 2, 29).instant())
        for digits, millis in (("8", 800), ("81", 810), ("008", 8), ("001", 1), ("000", 0)):
            for sep, suffix in ((":", "Z"), (".", "")):
                text = "1970-01-01T00:00" + sep + "00." + digits + suffix
                self.assertEqual(parsed(text, "%Y-%m-%dT%H:%M" + sep + "%S.%L" + suffix), Millis(millis))
                self.assertEqual(value(parse(text), {}, set()), Millis(millis))
        with self.assertRaises(Unsupported):
            parsed("2017-02-29", "%Y-%m-%d", onError="unmodeled")

    def test_offset_sign_day_and_abbreviation(self):
        for hours, minutes, n in (("+0445", "+285", 285), ("-0330", "-210", -210)):
            for fmt, text in (("%z", hours), ("%Z", minutes)):
                self.assertEqual(parsed("1/01/1970:" + text, "%m/%d/%Y:" + fmt), Millis(-n * 60_000))
        for suffix, minutes in ((" UTC", 0), (" GMT+02", 120), ("+0330", 210), ("-05:00", -300),
                                (" PDT", -420), (" CEST", 120), (" P", -180), (" L", 660)):
            stamp = "1970-01-01T00:00:00" + suffix
            self.assertEqual(value(parse(stamp), {}, set()), Millis(-minutes * 60_000))

    def test_null_input_and_conversion_precedence(self):
        for row in ({}, {"v": None}, {"v": Undefined()}):
            self.assertEqual(value(parse(onNull=False, onError=1), row, set()), False)
            for key in ("timezone", "format"):
                def attempt(text):
                    return value(parse(text, **{key: "$v"}, onError="error", onNull="empty"), row, set())
                self.assertIsNone(attempt("2017-07-11T17:05:19Z"))
                self.assertIsNone(attempt("2017-07"))
                self.assertEqual(attempt(5), "error")
        self.assertIs(value(parse(5, onError="$missing"), {}, set()), MISSING)
        self.assertIs(parsed("2017-07", "%Y-%m-%d", onError=False), False)
        with self.assertRaisesRegex(ExpressionFailure, "invalid_code"):
            parsed("2017", "%n", onError="unreachable")
