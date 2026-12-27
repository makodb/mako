import unittest
from math import radians

import contract
from mongo80 import geo_near as prox, geo_near_cases as cases
from mongo80.expressions import ExpressionFailure
from mongo80.geo_cases import point
from mongo80.terms import Distance, Unsupported, Violation, check


def select(m, query, **options):
    request = {"find": m.collection, "filter": query, **options}
    result = prox.find(list(m.state.data.values()), m.state.catalog.indexes, request, set())
    return [r["_id"] for r in result]


class ProximityTests(unittest.TestCase):
    def test_flat_order_is_nearest_first_then_sort_then_window(self):
        m = cases.prepare("flat", False)
        query = cases.near([0, 0])
        self.assertEqual(select(m, query), [2, 6, 4, 1, 5, 3, 7])
        self.assertEqual(select(m, query, skip=2, limit=2), [4, 1])
        self.assertEqual(select(m, query, sort={"_id": -1}, skip=2, limit=2), [5, 4])
        self.assertEqual(select(m, {**query, "group": 1}), [1, 5, 3, 7])

    def test_wrapping_and_both_distance_units(self):
        m = cases.prepare("earth")
        self.assertEqual(select(m, cases.near(point(0, 0))), [3, 5, 1, 4, 7, 6, 2])
        for name in ("$near", "$nearSphere"):
            self.assertEqual(select(m, cases.near(point(179, 0), name, maxDistance=250000)), [6, 2])
            self.assertEqual(select(m, cases.near(point(0, 0), name, minDistance=140000, maxDistance=500000)),
                             [1, 4])
        self.assertEqual(select(m, cases.near([0, 0], "$nearSphere", minDistance=0.03, maxDistance=0.08)),
                         [1, 4])

    def test_stage_filter_and_scale_are_independent(self):
        m = cases.prepare("earth")
        stage = cases.stage(point(0, 0), minDistance=120000, maxDistance=700000, includeLocs="used",
                            distanceMultiplier=0.001, query={"group": 1})
        results = prox.pipeline(cases.earth(), m.state.catalog.indexes, [stage], set())
        self.assertEqual([r["_id"] for r in results], [1, 7])
        self.assertEqual(results[0]["used"], point(2, 0))
        check(results[0]["distance"], radians(2) * 6378.1, {})
        for value in (radians(2), radians(2) * 6378100, 0, True, -1, float("inf"), float("nan")):
            with self.assertRaises(Violation):
                check(results[0]["distance"], value, {})
        with self.assertRaises(Unsupported):
            Distance(3, 2)

    def test_ties_and_uncertain_thresholds_are_not_sorted_by_id(self):
        m = cases.prepare("earth")
        with self.assertRaisesRegex(Unsupported, "threshold"):
            select(m, cases.near(point(0, 0), maxDistance=radians(1) * 6378100))
        with self.assertRaisesRegex(Unsupported, "ambiguous"):
            prox.ranked(cases.rows([(0, 1), (1, 0)], True), "place", (0, 0), "meters", {}, {}, set())

    def test_errors_have_distinct_causes_and_preserve_row_state(self):
        for history in cases.errors():
            step = history.steps[-2]
            self.assertTrue(any(k.startswith("near.") for k in step.rules))
            check(step.expect, {"ok": 0}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
            self.assertEqual(history.steps[-1].expect.fields["cursor"].fields["firstBatch"], cases.earth())
        m = cases.prepare("scan", indexed=False)
        with self.assertRaisesRegex(ExpressionFailure, "near.index"):
            select(m, cases.near(point(0, 0)))

    def test_driver_batches_and_restart_are_audited(self):
        for history in cases.clients():
            find, aggregate = [step.expect.fields for step in history.steps[2:4]]
            self.assertEqual([e["name"] for e in find["events"]], ["find", "getMore", "getMore"])
            self.assertEqual([e["name"] for e in aggregate["events"]], ["aggregate"] + ["getMore"] * 3)
            self.assertEqual([r["_id"] for r in find["rows"]], [r["_id"] for r in aggregate["rows"]])
        self.assertIn(cases.recovery(), contract.compile_plans("storage"))
        self.assertIn(cases.recovery(), contract.compile_plans("proximity"))
