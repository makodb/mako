"""Separate per-draw uniqueness from the published cumulative threshold."""

from dataclasses import replace
import unittest

import contract
from mongo80 import sample_series as series, stable_client
from mongo80.terms import Long, SampleTrial, Unsupported, Violation, check


class RepeatedDraws(unittest.TestCase):
    def test_threshold_counts_only_small_draws(self):
        rows = series.population()
        for reached in (249, 250, 1000):
            env = {}
            for i in range(100):
                current = [rows[(10 * i + offset) % reached] for offset in range(10)]
                check(SampleTrial(i + 1), current, env)
            self.assertEqual(len(next(iter(env.values()))[1]), reached)
            if reached < 250:
                with self.assertRaisesRegex(Violation, "reached 249"):
                    check(SampleTrial(101), rows, env)
            else:
                check(SampleTrial(101), rows[::-1], env)
                self.assertEqual(len(next(iter(env.values()))[1]), reached)
                with self.assertRaises(Violation):
                    check(SampleTrial(101), rows, env)

    def test_failure_does_not_advance_the_draw_or_change_the_members(self):
        env = {}
        rows = series.population()[:10]
        check(SampleTrial(1), rows, env)
        before = dict(env)
        for last in (rows[0], {**rows[9], "_id": True}, {**rows[9], "_id": Long(9)},
                     {**rows[9], "paddingStr": "other"}, SampleTrial.member(-1), SampleTrial.member(1000)):
            with self.assertRaises(Violation):
                check(SampleTrial(2), [*rows[:9], last], env)
        for ordinal in (1, 3, 101):
            with self.assertRaises(Violation):
                check(SampleTrial(ordinal), rows, env)
        for ordinal in (True, 0, 102):
            with self.assertRaises(Unsupported):
                SampleTrial(ordinal)
        self.assertEqual(before, env)
        check(SampleTrial(2), rows, env)
        self.assertEqual(len(next(iter(env.values()))[1]), 10)

    def test_exact_counts_requests_and_ground_data(self):
        raw, client = series.history(), next(stable_client.ordinary([series.client()]))
        self.assertEqual((len(raw.steps), len(client.steps)), (102, 102))
        self.assertEqual(raw.steps[0].request["documents"], series.population())
        for i, (r, c) in enumerate(zip(raw.steps[1:], client.steps[1:], strict=True), 1):
            self.assertEqual(r.request["pipeline"], c.request["pipeline"])
            self.assertEqual(r.request["pipeline"], series.request(1000 if i == 101 else 10))
            self.assertEqual(r.expect.fields["cursor"].fields["firstBatch"], SampleTrial(i))
            self.assertEqual(c.expect.fields["rows"], SampleTrial(i))
            self.assertEqual(len(c.expect.fields["events"]), 1)
        self.assertIn("sample.reach", raw.steps[-1].rules)
        self.assertIn("client.sample_reach", client.steps[-1].rules)
        for h, layer in ((raw, "wire"), (client, "client")):
            broken = replace(h, steps=h.steps[:37] + h.steps[38:])
            with self.assertRaisesRegex(ValueError, "invalid sample batch"):
                contract.validate([broken], contract.rulebook(), layer)
