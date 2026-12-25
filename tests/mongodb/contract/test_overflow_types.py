import unittest
from collections import Counter
from dataclasses import replace

import run

from mongo80 import arithmetic_plans, place_cases, round_types, stable_client
from mongo80.terms import Kind, Long, Unsupported, Violation, check


def batch(term):
    if "rows" in term.fields:
        return term.fields["rows"]
    reply = term.fields.get("reply", term)
    return reply.fields["cursor"].fields["firstBatch"]


class OverflowTypes(unittest.TestCase):
    def test_only_the_registered_comparison_can_reach_the_fixed_read(self):
        compared = []
        for plan in place_cases.histories():
            step = plan.steps[1]
            if not step.review or step.review.rule not in ("places.overflow_type", "directed.returned_type"):
                continue
            compared.append(plan.name)
            self.assertTrue(run.independent_tail(plan, 2))
            self.assertFalse(run.independent_tail(plan, 1))
            bad = replace(plan, steps=(*plan.steps[:2], replace(plan.steps[-1], request={"find": "elsewhere"})))
            self.assertFalse(run.independent_tail(bad, 2))
        self.assertIn("aggregate-place_lower", compared)

    def test_compute_limits_before_selecting_a_comparison(self):
        for n in (2147483644, 2147483645, -2147483644, -2147483645, Long(2147483647), True):
            self.assertIsNone(round_types.outside({"v": n, "p": -1}))
        for value in (2147483646, 2147483647, -2147483646, -2147483647, -2147483648):
            rounded = round_types.outside({"v": value, "p": -1})
            self.assertEqual(rounded, -2147483650 if value < 0 else 2147483650)
            rows = [{"_id": 1, "v": value, "p": -1}]
            for wrong in (rounded, float(rounded), Long(-rounded), Long(0)):
                with self.assertRaises(Unsupported):
                    round_types.width(rows, [{"_id": 1, "rounded": wrong}])

    def test_controls_are_exact_and_width_cannot_pass_as_the_value(self):
        totals = Counter()
        for plans in (arithmetic_plans.histories(), place_cases.histories(),
                      stable_client.ordinary(arithmetic_plans.clients()), stable_client.ordinary(place_cases.clients())):
            for plan in plans:
                for step in plan.steps:
                    review = getattr(step, "review", None)
                    if not review or review.rule not in (round_types.TYPE, round_types.CLIENT_TYPE):
                        continue
                    primary, width = batch(step.expect), batch(review.expect)
                    self.assertEqual(len(primary), len(width))
                    counted = 0
                    for value, alternate in zip(primary, width, strict=True):
                        if alternate["rounded"] is not Kind.INT32:
                            self.assertEqual(value, alternate)
                            continue
                        counted += 1
                        exact = value["rounded"]
                        self.assertIs(type(exact), Long)
                        self.assertGreater(abs(exact), 2 ** 31 - 1)
                        totals[review.rule, exact < 0] += 1
                        check(value, value, {})
                        with self.assertRaises(Violation):
                            check(alternate, value, {})
                        for candidate in (0, 2 ** 31 - 1, -(2 ** 31)):
                            row = dict(value, rounded=candidate)
                            check(alternate, row, {})
                            with self.assertRaises(Violation):
                                check(value, row, {})
                        for bad in (True, 0.0, Long(1), 2 ** 31, -(2 ** 31) - 1):
                            with self.assertRaises(Violation):
                                check(alternate, dict(value, rounded=bad), {})
                        trunc = "cut" if "cut" in value else "truncated"
                        with self.assertRaises(Violation):
                            check(alternate, {**value, "rounded": 0, trunc: 0}, {})
                    self.assertEqual(counted, 1)
        self.assertEqual(totals, {(rule, negative): count for negative in (False, True)
                                  for rule, count in ((round_types.TYPE, 31), (round_types.CLIENT_TYPE, 6))})
