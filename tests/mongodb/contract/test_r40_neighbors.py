"""One selected R40 member makes endpoint errors distinguishable from grouping errors."""

from dataclasses import replace
import unittest

import run
from mongo80 import renard_cases as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


class R40Neighbors(unittest.TestCase):
    def test_all_three_points_and_both_sides_of_each_named_edge(self):
        values = [10 * n for n in cases.SERIES["R40"]]
        extended = [950, *values, 10000]
        inputs = dict(cases.r40())
        self.assertEqual(list(inputs), ["below", "exact", "above", "low", "middle", "high"])
        for i, edge in enumerate(values):
            below, _, above = extended[i:i + 3]
            self.assertEqual([inputs[k][i] for k in ("below", "exact", "above")], [edge - 1, edge, edge + 1])
            self.assertEqual(cases.interval(cases.SERIES["R40"], edge), (below, above))
            self.assertEqual(cases.interval(cases.SERIES["R40"], edge - 1), (below, edge))
            points = [inputs[k][i] for k in ("above", "low", "middle", "high")]
            self.assertEqual(sorted(set(points)), points)
            for key in points:
                self.assertEqual(cases.interval(cases.SERIES["R40"], key), (edge, above))

    def test_all_isolated_requests_have_the_exact_identifier_and_preserve_the_source(self):
        raw = [p for p in cases.histories() if cases.R40_PREFIX in p.name]
        calls = [p for p in stable_client.ordinary(cases.clients()) if cases.R40_PREFIX in p.name]
        for (label, keys), plan, client in zip(cases.r40(), raw, calls, strict=True):
            self.assertEqual(len(plan.steps), 42)
            self.assertEqual(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"], cases.records(*keys))
            for h in (plan, client):
                self.assertTrue(run.independent_tail(h, 2))
                self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 2))
            for i, (wire, call) in enumerate(zip(plan.steps[1:-1], client.steps[1:-1], strict=True)):
                rows = wire.expect.fields["cursor"].fields["firstBatch"]
                self.assertTrue(same_pattern(rows, call.expect.fields["rows"]))
                choice, bucket = wire.request["pipeline"]
                self.assertEqual(choice, {"$match": {"_id": i}})
                self.assertEqual(bucket["$bucketAuto"]["granularity"], "R40")
                first, second = (cases.interval(t, keys[i]) for t in cases.R40_RULES[3:])
                self.assertEqual(bool(wire.review), first != second)
                actual = {"_id": {"min": first[0], "max": first[1]}, "count": 1, "members": [i]}
                check(rows, [actual], {})
                if wire.review:
                    extra = wire.review.expect.fields["cursor"].fields["firstBatch"]
                    self.assertTrue(same_pattern(extra, call.review.expect.fields["rows"]))
                    self.assertEqual(call.review.expect.fields["events"], call.expect.fields["events"])
                    with self.assertRaises(Violation):
                        check(extra, [actual], {})
                    actual["_id"] = {"min": second[0], "max": second[1]}
                    check(extra, [actual], {})
