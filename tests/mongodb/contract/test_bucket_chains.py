"""Consecutive preferred intervals independently of decimal rounding."""

from copy import deepcopy
from dataclasses import replace
from math import inf, nan, nextafter
import unittest

import run
from mongo80 import bucket_chains as cases, stable_client
from mongo80.terms import Long, Unsupported, Violation, check, same_pattern


def reply(grid):
    edges = [v * 10 for v in grid] + [grid[0] * 100]
    return [{"point" + str(i): [{"_id": {"min": low, "max": high}, "count": 1, "members": [i]}]
             for i, (low, high) in enumerate(zip(edges, edges[1:]))}]


class PreferredChains(unittest.TestCase):
    def test_intersection_and_both_readings_in_both_transports(self):
        grids = list(cases.grids())
        self.assertEqual([len(grid[2]) for grid in grids], [5, 10, 20, 40, 80, 6, 12, 24, 48, 96, 192, 3, 40])
        for (label, name, a, b), raw, driver in zip(grids, cases.histories(),
                                                    stable_client.ordinary(cases.clients()), strict=True):
            rows = raw.steps[1].expect.fields["cursor"].fields["firstBatch"]
            self.assertTrue(same_pattern(rows, driver.steps[1].expect.fields["rows"]))
            self.assertIn(label, raw.name)
            docs = raw.steps[0].request["documents"]
            self.assertEqual(raw.steps[2].expect.fields["cursor"].fields["firstBatch"], docs)
            self.assertEqual(driver.steps[2].expect.fields["rows"], docs)
            stages = raw.steps[1].request["pipeline"]
            self.assertEqual(stages, driver.steps[1].request["pipeline"])
            for grid in (a, b):
                edges = [v * 10 for v in grid] + [grid[0] * 100]
                for i, (lo, hi, doc) in enumerate(zip(edges[:-1], edges[1:], docs, strict=True)):
                    self.assertTrue(lo < doc["v"] < hi)
                    match, bucket = stages[0]["$facet"]["point" + str(i)]
                    self.assertEqual(match, {"$match": {"_id": i}})
                    self.assertEqual(bucket["$bucketAuto"]["granularity"], name)
                check(rows, reply(grid), {})
            for plan in (raw, driver):
                self.assertTrue(run.independent_tail(plan, 2))
                self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 2))

    def test_shared_cut_may_vary_but_must_be_identical_and_strictly_interior(self):
        _, predicate = cases.trace([1500, 3000], 1000, "R5")
        for v in (1500, 3000, True, nan, inf, nextafter(1500, 3000), nextafter(3000, 1500), Long(2270)):
            data = reply((100, 200))
            data[0]["point0"][0]["_id"]["max"] = v
            data[0]["point1"][0]["_id"]["min"] = v
            if 1500 < v < 3000:
                check(predicate, data, {})
                data[0]["point1"][0]["_id"]["min"] = 2000
            env = {}
            with self.assertRaises(Violation):
                check(predicate, data, env)
            self.assertEqual(env, {})

    def test_each_branch_accounts_for_exactly_its_own_singleton(self):
        _, predicate = cases.trace([1500, 3000], 1000, "R5")
        source = reply((100, 200))
        for key, value in (("count", True), ("members", [0]), ("members", [1, 1]),
                           ("_id", {"min": 2000, "max": 9999})):
            changed = deepcopy(source)
            changed[0]["point1"][0][key] = value
            with self.assertRaises(Violation):
                check(predicate, changed, {})
        for value in ([], source * 2, [{"point0": source[0]["point0"]}]):
            with self.assertRaises(Violation):
                check(predicate, value, {})

    def test_undefined_intersections(self):
        for table in ((101, 200, 300), (100, 200), (100, 301, 400), (100, 200, 200)):
            with self.assertRaises(Unsupported):
                cases.probes((100, 200, 300), table)
