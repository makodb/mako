import unittest

from mongo80 import calendar_grids as cases
from mongo80.aggregation import pipeline
from mongo80.calendar import Civil
from mongo80.gap_cases import densify
from mongo80.terms import Unsupported, Violation, check


class CalendarGridTests(unittest.TestCase):
    def test_seven_axes_and_six_steps(self):
        for unit in cases.UNITS:
            for label, _, limits in cases.groups():
                rows, stages = self.case((unit or "number") + "_" + label)
                self.assertEqual(len(stages), len(limits) * 6)
                for (stage, step) in zip(stages, cases.STEPS * len(limits), strict=True):
                    arg = stage[-1]["$densify"]["range"]
                    self.assertEqual((arg.get("unit"), arg["step"]), (unit, step))
                    self.assertEqual("unit" in arg, unit is not None)
                    rules = set()
                    result = pipeline(rows, stage, rules)
                    self.assertEqual("gaps.empty_grid" in rules, label == "empty")
                    self.assertEqual("gaps.null_axis" in rules, label in ("sparse", "null"))
                    self.assertEqual("gaps.calendar" in rules, unit in ("month", "quarter", "year"))
                    self.assertTrue(result)

    @staticmethod
    def case(name):
        return next((data, stages) for label, data, stages in cases.cases() if label == name)

    def test_month_clamp_changes_the_next_point(self):
        data, stages = self.case("clamp_month")
        result = pipeline(data, stages[0], set())
        actual = data + [{"val": Civil(2024, month, 29).instant()} for month in (2, 3, 4)]
        check(result, actual[::-1], {})
        actual[2] = {"val": Civil(2024, 3, 31).instant()}
        with self.assertRaises(Violation):
            check(result, actual, {})

    def test_no_observed_position(self):
        rows = [{"_id": 1}, {"_id": 2, "x": None}]
        stage = densify([-1, 2], keys=())
        result = pipeline(rows, [stage], set())
        expected = rows + [{"x": i} for i in (-1, 0, 1)]
        check(result, expected, {})
        for bad in (expected[1:], expected[:1] + expected[2:], expected + [{"x": 2}]):
            with self.assertRaises(Violation):
                check(result, bad, {})
        with self.assertRaises(Unsupported):
            pipeline(rows, [densify("full", keys=())], set())
        with self.assertRaises(Unsupported):
            pipeline([], [densify([Civil(2000, 1, 1).instant(), Civil(2020, 1, 1).instant()],
                                  unit="month", keys=())], set())

    def test_both_wrong_axis_orders_and_each_unit(self):
        wire = list(cases.histories(driver=False))
        driver = list(cases.histories(driver=True))
        self.assertEqual(len(wire), len(driver))
        raw = [s for p in wire for s in p.steps if "gaps.axis_code" in s.rules]
        calls = [s for p in driver for s in p.steps if "client.grid_error" in s.rules and s.command == "aggregate"]
        self.assertEqual((len(raw), len(calls)), (6, 6))
        for step in raw:
            self.assertEqual(step.expect.fields["code"], 6053600)
