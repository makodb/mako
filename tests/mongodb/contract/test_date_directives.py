from dataclasses import replace
import unittest

from mongo80 import date_directives as d, stable_client
from mongo80.calendar import Civil
from mongo80.terms import Violation, check, same_pattern
import run


def result(step):
    row, = step.expect.fields["cursor"].fields["firstBatch"]
    return row["result"]


class DateDirectives(unittest.TestCase):
    def test_output_fields_include_displacements_and_sunday(self):
        self.assertEqual(d.CODES, "bBdGHjLmMSuUVwYzZ%")
        expected = ["Jan", "January", "01", "2016", "06", "001", "005", "01", "48", "04",
                    "7", "01", "52", "1", "2017", "+0445", "285", "%"]
        for h in list(d.histories())[:2]:
            self.assertEqual([result(s) for s in h.steps[1:19]], expected)
            self.assertTrue(all(s.review is None for s in h.steps))

    def test_complete_inputs_use_civil_ordinal_and_two_week_systems(self):
        for h in list(d.histories())[4:]:
            self.assertEqual(len(h.steps), 20)
            for code, s in zip(d.CODES, h.steps[1:-1], strict=True):
                if code in "HMSL":
                    expected = Civil(2017, 1, 1, 2, 3, 4, 5).instant()
                elif code in "zZ":
                    expected = Civil(2017, 1, 1).instant(285)
                elif code == "j":
                    expected = Civil(2017, 10, 30).instant()
                else:
                    expected = Civil(2017, 1, 1).instant()
                self.assertEqual(result(s), expected, code)

    def test_conversion_fallback_is_distinct_from_layout_error(self):
        for h in list(d.histories())[:4]:
            if "incomplete" in h.name:
                self.assertEqual([result(s) for s in h.steps[1:19]], list(range(18)))
            for s, code in zip(h.steps[19:-1], [18536, 18535, 18535, 18535], strict=True):
                error = {"ok": 0., "errmsg": "layout", "code": code}
                check(s.expect, error, {})
                with self.assertRaises(Violation):
                    check(s.expect, {**error, "code": 241}, {})

    def test_secondary_requires_input_and_matching_server_error(self):
        for driver, plans in enumerate((d.histories(), stable_client.ordinary(d.clients()))):
            count = 0
            for h in plans:
                for code, step in zip(d.CODES, h.steps[1:19], strict=True):
                    second = getattr(step, "review", None)
                    self.assertEqual(second is not None, "output" not in h.name and code in "Uw")
                    if second is None:
                        continue
                    count += 1
                    choice = second.expect
                    if driver:
                        self.assertTrue(same_pattern(step.expect.fields["events"], choice.fields["events"]))
                        self.assertFalse(choice.fields["success"])
                        error = {"message": "layout", "domain": "server", "code": 18536}
                        check(choice.fields["error"], error, {})
                        with self.assertRaises(Violation):
                            check(choice.fields["error"], {**error, "code": 18535}, {})
                        choice = choice.fields["reply"]
                    check(choice, {"ok": 0., "code": 18536, "errmsg": "layout"}, {})
                self.assertTrue(run.independent_tail(h, len(h.steps) - 1))
                self.assertFalse(run.independent_tail(h, 1))
                self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 2))
            self.assertEqual(count, 8)
