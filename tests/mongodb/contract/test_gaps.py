import unittest

import contract
from mongo80 import gap_cases as cases, gaps
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure
from mongo80.terms import Millis, Unsupported, Violation, check


class GapTests(unittest.TestCase):
    def test_first_existing_position_appears_once_in_global_grid(self):
        for data in (cases.readings(), cases.readings()[:1] + cases.readings()[2:]):
            rules = set()
            rows = pipeline(data, cases.full(), rules)
            self.assertIn("gaps.occupied", rules)
            self.assertEqual([r["x"] for r in rows if r["p"] == 2], [0, 2, 4] + ([6] if len(data) == 4 else []))
            self.assertEqual([r for r in rows if r["p"] == 2 and r["x"] == 2], [data[-1]])
            with self.assertRaises(Violation):
                check(rows, rows + [{"p": 2, "x": 2}], {})

    def test_carry_without_sort_follows_the_incoming_order_and_preserves_each_id(self):
        source = [{"_id": 1, "v": 0}, {"_id": 2}, {"_id": 3, "v": False}, {"_id": 4, "v": None}]
        stage = cases.fill({"v": cases.CARRY})
        expected = pipeline(source, [stage], set())
        forward = [source[0], {"_id": 2, "v": 0}, source[2], {"_id": 4, "v": False}]
        backward = [source[-1], source[2], {"_id": 2, "v": False}, source[0]]
        check(expected, forward, {})
        check(expected, backward, {})
        for invalid in (forward[:-1], forward * 2, [*forward[:3], {"_id": 4, "v": 0}],
                        [source[2], *forward[1:]], [*backward[:2], source[1], source[0]]):
            with self.assertRaises(Violation):
                check(expected, invalid, {})
        fixed = pipeline(source, [{"$sort": {"_id": 1}}, stage, cases.SORT], set())
        check(fixed, forward, {})
        with self.assertRaises(Violation):
            check(fixed, backward, {})
        with self.assertRaisesRegex(ExpressionFailure, "gaps.order"):
            pipeline(source, [cases.fill({"v": cases.LINEAR})], set())
        unchanged = pipeline(source, [cases.fill({"v": {}}), cases.SORT], set())
        check(unchanged, source, {})
        with self.assertRaises(Violation):
            check(unchanged, forward, {})

    def test_explicit_bounds_are_half_open_and_original_rows_are_preserved(self):
        data = [{"_id": 1, "p": 1, "x": -2}, {"_id": 2, "p": 1, "x": 2},
                {"_id": 3, "p": 1, "x": 6}, {"_id": 4, "p": 1}]
        for lower in range(-3, 6):
            for upper in range(lower, 7):
                for step in (1, 2, 3):
                    result = pipeline(data, [cases.densify([lower, upper], step)], set())
                    generated = [{"x": x, "p": 1} for x in range(lower, upper, step) if x not in (-2, 2, 6)]
                    check(result, generated + data[::-1], {})
                    if lower == upper:
                        with self.assertRaises(Violation):
                            check(result, data + [{"x": lower, "p": 1}], {})
        with self.assertRaises(Unsupported):
            pipeline(data, [cases.densify([0, 1000])], set())

    def test_global_and_local_start_positions_with_off_grid_observations(self):
        data = [{"_id": 1, "p": 1, "x": 600}, {"_id": 2, "p": 1, "x": 950},
                {"_id": 3, "p": 2, "x": 1250}, {"_id": 4, "p": 2, "x": 1700}]
        local = pipeline(data, [cases.densify("partition", 200)], set())
        check(local, data + [{"x": 800, "p": 1}, {"x": 1450, "p": 2}, {"x": 1650, "p": 2}], {})
        full = pipeline(data, [cases.densify("full", 200)], set())
        generated = [{"x": x, "p": p} for p in (1, 2) for x in range(600, 1701, 200) if (p, x) != (1, 600)]
        check(full, data + generated, {})
        for wrong in (data, data + generated + [generated[0]], data + [{"_id": 5, **generated[0]}] + generated[1:]):
            with self.assertRaises(Violation):
                check(full, wrong, {})

    def test_new_dates_use_the_requested_unit(self):
        rows = [{"x": Millis(-60000), "_id": 1}, {"x": Millis(60000), "_id": 2}]
        result = pipeline(rows, [cases.densify("full", unit="minute", keys=())], set())
        check(result, [rows[0], {"x": Millis(0)}, rows[1]], {})
        with self.assertRaises(Violation):
            check(result, [rows[0], {"x": 0}, rows[1]], {})
        for spec, reason in ((cases.densify(), "axis"), (cases.densify(step=1.5, unit="hour"), "time_step"),
                             (cases.densify([0, 3], unit="minute"), "bounds_type")):
            with self.assertRaisesRegex(ExpressionFailure, reason):
                pipeline(rows, [spec], set())

    def test_independent_linear_keys_and_missing_points(self):
        data = cases.readings()
        rules = set()
        out = pipeline(data, cases.combined(), rules)
        self.assertIn("gaps.independent", rules)
        self.assertEqual(len(out), 10)
        check(out[1], {"x": 1, "p": 1, "v": 4}, {})
        check(out[6], {"x": 3, "p": 2, "v": 3.5}, {})
        with self.assertRaisesRegex(ExpressionFailure, "linear_key"):
            gaps.fill(cases.gaps(), {"sortBy": {"x": 1}, "output": {"v": cases.LINEAR}}, set(), {})
        self.assertEqual(data, cases.readings())

    def test_null_replacement_leaves_false_zero_and_empty_text(self):
        out = pipeline(cases.samples(), cases.replace_empty(), set())
        self.assertEqual((out[0]["count"], out[1]["count"]), (4, 6))
        self.assertEqual(out[0]["kind"], "default")
        self.assertEqual(out[1]["kind"], "kept")
        for n in (2, 3):
            check(out[n], cases.samples()[n], {})
