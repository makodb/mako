import unittest

import contract
import sources
from mongo80 import series, series_cases as cases
from mongo80.aggregation import pipeline
from mongo80.expressions import MISSING
from mongo80.terms import Long, Millis, Unsupported, Violation, check
from mongo80.windows import InvalidWindow, validate


class SeriesTests(unittest.TestCase):
    def test_population_and_sample_use_different_divisors(self):
        pairs = [(1, 2), (3, 6), ("text", 3), (5, None), (MISSING, 4)]
        check(series.covariance("$covariancePop", pairs), 2.0, {})
        check(series.covariance("$covarianceSamp", pairs), 4.0, {})
        out = pipeline(cases.pair_data(), cases.covariance(), set())
        check(out[1]["p"], -3.0, {})
        check(out[1]["s"], -6.0, {})
        self.assertTrue(all(r["one"] is None for r in out))

    def test_population_singleton_is_zero_and_the_shared_null_note_is_separate(self):
        setup, question, _ = cases.singleton().steps
        row = setup.request["documents"][0]
        cursor = question.review.expect.fields["cursor"].fields

        def response(p):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": cursor["ns"], "firstBatch": [{**row, "p": p}]}}

        for answer in (0, 0.0):
            check(question.expect, response(answer), {})
        check(question.review.expect, response(None), {})
        with self.assertRaises(Violation):
            check(question.review.expect, response(0), {})
        for answer in (None, False, 1, -1, "0"):
            with self.assertRaises(Violation):
                check(question.expect, response(answer), {})

    def test_endpoint_slopes_and_trapezoids_use_partition_order(self):
        for key, scale, unit, factor in (("x", 1, {}, 1), ("at", 60000, {"unit": "minute"}, 1),
                                         ("at", 900000, {"unit": "hour"}, 0.25)):
            out = pipeline(cases.samples(scale), cases.curve(key, **unit), set())
            # At x=2, the neighbors are (0,2) and (4,4). The value 8
            # at the current observation affects the area but not the slope.
            units = series.UNITS[unit["unit"]] if unit else 1
            check(out[0]["slope"], 2 / (4 * scale) * units, {})
            check(out[0]["area"], 32 * factor, {})
            check(out[0]["running"], 10 * factor, {})
            check(out[1]["running"], 0, {})
            check(out[2]["area"], 32 * factor, {})
            check(out[2]["slope"], -2 / (2 * scale) * units, {})
        with self.assertRaises(Unsupported):
            series.ratio(1, 3)
        with self.assertRaisesRegex(InvalidWindow, "time_axis"):
            pipeline(cases.samples(), cases.curve("x", unit="minute"), set())

    def test_published_hourly_speeds_fix_binary64_order(self):
        history = cases.rides()
        result = pipeline(history, cases.speeds(), set())
        vectors = sources.rows("derivative")
        self.assertEqual(len(vectors), 3)
        for n, pair in enumerate(vectors):
            a, b = history[2*n:2*n+2]
            self.assertEqual((a["v"], b["v"]), (pair["start"], pair["end"]))
            self.assertEqual(b["at"].value - a["at"].value, pair["milliseconds"])
            for row in result[2*n:2*n+2]:
                check(row["mph"], pair["hourly"], {})
        wrong = (b["v"] - a["v"]) / (pair["milliseconds"] / 3600000)
        with self.assertRaises(Violation):
            check(result[-1]["mph"], wrong, {})

    def test_explicit_frame_and_smoothing_parameter_exclusion(self):
        for name, fields, rule in (("$derivative", {"input": "$v"}, "derivative_frame"),
                                   ("$expMovingAvg", {"input": "$v", "N": 3, "alpha": 0.5}, "smoothing"),
                                   ("$expMovingAvg", {"input": "$v"}, "smoothing")):
            with self.assertRaisesRegex(InvalidWindow, rule):
                validate({"v": {name: fields}}, {"x": 1})
        out = pipeline(cases.samples(), cases.average(), set())
        for row, expected in zip(out, [5, 2, 10, 7.5, 4.5, 9, 5.25], strict=True):
            check(row["byN"], expected, {})
            check(row["byAlpha"], expected, {})
        check(out[0]["slow"], 3.5, {})

    def test_interpolation_and_last_observation_preserve_source_data(self):
        for key in ("x", "at"):
            data = cases.gaps()
            out = pipeline(data, cases.fill(key), set())
            for row, original in zip(out, data, strict=True):
                self.assertEqual({k: v for k, v in row.items() if k not in ("linear", "carried")}, original)
            check(out[1]["linear"], 5, {})
            check(out[1]["carried"], 0, {})
            check(out[4]["linear"], 2.5, {})
            check(out[9]["carried"], 10, {})
            self.assertIsNone(out[9]["linear"])
            self.assertIsNone(out[3]["carried"])
            self.assertIsNone(out[-1]["linear"])
        with self.assertRaises(Unsupported):
            series.fill([2, None, 3], 1, True, [0, 2, 3])
        self.assertEqual(series.fill([False, None], 1, False, [0, 1]), False)
        self.assertIsNone(series.fill([MISSING, 1], 0, True, [Millis(0), Millis(1)]))
