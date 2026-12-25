"""Mixed double/decimal grid arithmetic, BSON preservation and rejection."""

from decimal import localcontext
import unittest

from mongo80 import grid_cases as cases, stable_client
from mongo80.aggregation import pipeline
from mongo80.decimal128 import parse
from mongo80.gap_cases import densify
from mongo80.terms import Decimal128, DecimalResult, Unsupported, Violation, check


def generate(points, step, **opts):
    return pipeline([{"_id": i, "x": x} for i, x in enumerate(points)],
                    [densify("full", step, keys=(), **opts), {"$sort": {"x": 1}}], set())


class NumericGridTests(unittest.TestCase):
    def test_switch_back_to_double_at_an_original_coordinate(self):
        points = [parse("10"), 5.0, parse("0")]
        rows = generate(points, 1.0)
        self.assertEqual([type(r["x"]) for r in rows], [Decimal128] * 5 + [float] * 5 + [Decimal128])
        self.assertEqual([r["_id"] for r in rows if "_id" in r], [2, 1, 0])
        promoted = generate(points, parse("1"))
        self.assertEqual([type(r["x"]) for r in promoted], [Decimal128] * 5 + [float] + [Decimal128] * 5)
        self.assertEqual([r["x"] for r in rows[5:10]], [5., 6., 7., 8., 9.])

    def test_repeated_binary_additions_preserve_a_position_below_one(self):
        points = [parse("0"), .5, parse("1")]
        rows = generate(points, .1)
        self.assertEqual(len(rows), 12)
        self.assertEqual([r["x"] for r in rows[5:-1]],
                         [.5, .6, .7, .7999999999999999, .8999999999999999, .9999999999999999])
        with localcontext() as ctx:
            ctx.prec = 3
            promoted = cases.observe(generate(points, parse(".1")))
            self.assertEqual(len(promoted), 11)
            for i in range(1, 10):
                if i != 5:
                    check(promoted[i], {"x": parse(f".{i}")}, {})
            self.assertEqual(promoted[5], {"_id": 1, "x": .5})

    def test_precision_is_independent_of_host_decimal_precision(self):
        with localcontext() as ctx:
            ctx.prec = 2
            out = cases.observe(generate([0., 1.], parse(".1243568735894448377382")))
            self.assertEqual(len(out), 10)
            check(out[3], {"x": parse(".3730706207683345132146")}, {})
            for bad in (.3730706207683345, parse(".3730706207683345132145"), parse(".3730706207683345")):
                with self.assertRaises(Violation):
                    check(out[3], {"x": bad}, {})

    def test_preserve_original_quantum_and_check_generated_type(self):
        original = {"_id": 1, "x": parse("0.00")}
        first, second = cases.observe([original, {"x": parse("0.10")}])
        self.assertEqual(first, original)
        self.assertIsInstance(second["x"], DecimalResult)
        check(second, {"x": parse(".1")}, {})
        with self.assertRaises(Violation):
            check(first, {"_id": 1, "x": parse("0")}, {})
        for wrong in ({"x": .1}, {"x": parse(".10"), "_id": 1}):
            with self.assertRaises(Violation):
                check(second, wrong, {})

    def test_nonadvancing_inexactly_aligned_or_oversized_grids_are_outside_the_profile(self):
        for points, step in (([.0, 1.], .0), ([0., 1.], parse("-1")), ([0., float("nan")], .5),
                             ([float("inf"), 1.], .5), ([0., parse("0")], .1),
                             ([1e19, 1e20], .25), ([0., .125, 1.], .25), ([0., 1.], parse(".0005"))):
            with self.subTest(points=points, step=step), self.assertRaises(Unsupported):
                generate(points, step)
        with self.assertRaises(Unsupported):
            generate([0., 1.], 1., unit="minute")

    def test_driver_events_batches_and_error_agree_with_the_wire_programs(self):
        server = list(cases.histories())
        driver = list(stable_client.ordinary(cases.clients()))
        self.assertEqual(len(server), 9)
        for h, c in zip(server, driver, strict=True):
            self.assertEqual(h.name.removeprefix("aggregate-"), c.name.removeprefix("driver-"))
            a, b = h.steps[1], c.steps[1]
            if "gaps.decimal_bounds" in a.rules:
                self.assertEqual(a.expect.fields["code"], 5876900)
                self.assertEqual(b.expect.fields["reply"], a.expect)
                self.assertEqual(b.expect.fields["error"].fields["code"], 5876900)
                with self.assertRaises(Violation):
                    check(a.expect, {"ok": 0., "code": 5876900, "errmsg": "bad", "cursor": {}}, {})
            else:
                rows = a.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(rows, b.expect.fields["rows"])
                self.assertEqual(len(b.expect.fields["events"]), 1 + len(rows) // 8)
            self.assertEqual(c.steps[2].command, "find")
