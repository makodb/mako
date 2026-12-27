from dataclasses import replace
from math import inf, nan
import unittest

import run
from mongo80 import bucket_cases as cases, granularity as preferred, stable_client
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure
from mongo80.terms import Bag, Long, Unsupported, Violation, check


def intervals(keys, n=2, name="R5"):
    return pipeline(cases.records(*keys), [cases.auto(n, granularity=name)], set())


def counts(*triples):
    return [{"_id": {"min": low, "max": high}, "count": count} for low, high, count in triples]


class PreferredTests(unittest.TestCase):
    def test_strict_neighbors_in_all_nominal_series(self):
        self.assertEqual(len(preferred.SERIES), 12)
        for name, series in preferred.SERIES.items():
            self.assertEqual(len(series), 3 if name == "1-2-5" else int(name[1:]))
            self.assertEqual(sorted(set(series)), list(series))
            self.assertEqual(series[0], 100)
            for i, c in enumerate(series):
                lower = (series[i - 1], 2 if i else 1)
                higher = (series[(i + 1) % len(series)], 2 if i + 1 < len(series) else 3)
                self.assertEqual(preferred.nominal(c, name, False), lower)
                self.assertEqual(preferred.nominal(c, name, True), higher)
        self.assertEqual(preferred.SERIES["R5"], (100, 160, 250, 400, 630))
        self.assertEqual(preferred.SERIES["E6"], (100, 150, 220, 330, 470, 680))
        self.assertEqual(preferred.E192[185], 920)
        self.assertEqual(preferred.nominal(9.191, "E192", True), (920, 0))
        self.assertEqual(preferred.nominal(0.01, "1-2-5", False), (500, -3))

    def test_nominal_and_rounded_roots_are_distinct_only_when_the_reply_changes(self):
        self.assertEqual(preferred.GEOMETRIC["E192"][185], 919)
        self.assertEqual(preferred.GEOMETRIC["E6"], (100, 150, 220, 320, 460, 680))
        for name in ("R5", "1-2-5", "E48", "E96"):
            self.assertEqual(preferred.GEOMETRIC[name], preferred.SERIES[name])
        for name in ("R10", "R20", "R40", "R80", "E6", "E12", "E24", "E192"):
            self.assertNotEqual(preferred.GEOMETRIC[name], preferred.SERIES[name])
        raw = {p.name.removeprefix("aggregate-"): p for p in cases.histories()}
        probes = 0
        for plan in stable_client.ordinary(cases.clients()):
            if not plan.name.startswith("driver-preferred_"):
                continue
            wire = raw[plan.name.removeprefix("driver-")]
            for a, b in zip(wire.steps, plan.steps, strict=True):
                self.assertEqual(a.review is None, getattr(b, "review", None) is None)
                if a.review:
                    probes += 1
                    self.assertEqual(a.review.rule, "bucket.root_series")
                    self.assertEqual(b.review.rule, "client.bucket_root_series")
                    alternate = a.review.expect.fields["cursor"].fields["firstBatch"]
                    self.assertEqual(b.review.expect.fields["rows"], alternate)
                    self.assertNotEqual(a.expect.fields["cursor"].fields["firstBatch"], alternate)
        self.assertEqual(probes, 15)

    def test_rounded_edges_consume_all_smaller_values_but_exclude_equal(self):
        check(intervals((24, 15, 30, 50, 1)), counts((0.63, 25, 3), (25, 63, 2)), {})
        check(intervals((24, 15, 30, 9, 3, 7, 101), 5),
              counts((2.5, 4, 1), (4, 10, 2), (10, 16, 1), (16, 25, 1), (25, 160, 2)), {})
        check(intervals((0, 5, 10, 14, 15)), counts((0, 16, 5)), {})
        check(intervals((0, 5, 10, 15, 30)), counts((0, 16, 4), (16, 40, 1)), {})
        result = intervals((0, 5, 10, 16, 30))
        check(result, counts((0, 16, 3), (16, 40, 2)), {})
        for bad in (counts((0, 16, 4), (16, 40, 1)), counts((0, 15, 3), (15, 40, 2))):
            with self.assertRaises(Violation):
                check(result, bad, {})

    def test_zero_infinity_and_smallest_subnormal(self):
        check(intervals((0, 0, 0, 0)), counts((0, 0, 4)), {})
        check(intervals((0, 0, 0, 1)), counts((0, 0.63, 3), (0.63, 1.6, 1)), {})
        check(intervals((inf, inf, inf, inf)), counts((inf, inf, 4)), {})
        check(intervals((1, inf, inf, inf)), counts((0.63, inf, 4)), {})
        check(intervals((1, 1, 1, inf)), counts((0.63, 1.6, 3), (1.6, inf, 1)), {})
        check(intervals([2.0**-1074], Long(8), "R80"), counts((0, 1.02e-321, 1)), {})
        with self.assertRaises(Unsupported):
            intervals([2.0**-1073], Long(8), "R80")

    def test_binary_boundary_widths_and_strict_power_edges(self):
        for source, below, above in ((2**30, 2**29, Long(2**31)),
                                     (Long(2**31), 2**30, Long(2**32)),
                                     (Long(2**62 + 1), Long(2**62), 2.0**63),
                                     (2.0**63, Long(2**62), 2.0**64),
                                     (0.125, 0.0625, 0.25), (0.1, 0.0625, 0.125)):
            result = intervals([source], 1, "POWERSOF2")
            check(result, counts((below, above, 1)), {})
            with self.assertRaises(Violation):
                check(result, counts((below, int(above) if type(above) is not int else Long(above), 1)), {})
        check(intervals((1, 2, 3, 4), 2, "POWERSOF2"), counts((0.5, 4, 3), (4, 8, 1)), {})

    def test_cuts_use_the_key_and_push_uses_the_incoming_order(self):
        name, rows, stages = next(data for data in cases.preferred_sets() if data[0] == "preferred_order")
        result = pipeline(rows, stages[0], set())
        self.assertIsInstance(result, Bag)
        self.assertEqual([p["ids"] for p in result.members], [[7, 5, 4, 2, 1], [8, 6, 3, 0]])

    def test_specific_error_codes_in_both_command_profiles(self):
        for v, name, code in (("x", "R5", 40258), (nan, "R5", 40259), (-1, "R5", 40260),
                              (inf, "POWERSOF2", 11785400)):
            with self.assertRaises(ExpressionFailure) as error:
                intervals([v], 1, name)
            self.assertEqual(error.exception.code, code)
        for client in (False, True):
            plans = list(cases.preferred_trials(driver=client))
            self.assertEqual([p.steps[2].expect.fields["code"] for p in plans], [40258, 40260, 40259, 11785400])
            for plan in plans:
                self.assertEqual([s.command for s in plan.steps], ["insert", "aggregate", "aggregate", "find"])

    def test_independent_readbacks_cannot_accept_a_different_plan(self):
        for plans in (cases.histories(), stable_client.ordinary(cases.clients())):
            plan = next(p for p in plans if p.name.endswith("preferred_R5"))
            self.assertFalse(run.independent_tail(plan, 1))
            for index in (2, 3):
                self.assertTrue(run.independent_tail(plan, index))
                changed = replace(plan, steps=(*plan.steps[:-1], plan.steps[0]))
                self.assertFalse(run.independent_tail(changed, index))
