"""Routing changes scope, never the chosen document or unique ID."""

from dataclasses import replace
import unittest

import contract
from mongo80 import owners, replica, shard_samples as sm, stable_client
from mongo80.terms import Sample, SamplePage, Violation, check


class RoutedDraws(unittest.TestCase):
    def test_direct_aggregate_uses_the_right_resident_rows(self):
        steps = sm.history().steps
        one, two = [s for s in steps if "sample.member" in s.rules]
        self.assertTrue(one.on_member)
        self.assertIs(type(two), owners.DataStep)
        a, b = [s.expect.fields["cursor"].fields["firstBatch"] for s in (one, two)]
        self.assertEqual((a.count, b.count), (3, 3))
        self.assertEqual([d["_id"] for d in a.population], list(range(-200, 0)))
        self.assertEqual([d["_id"] for d in b.population], list(range(200)))
        check(a, a.population[:3], {})
        check(b, b.population[-3:], {})
        with self.assertRaises(Violation):
            check(a, b.population[:3], {})
        before, other, after, again = (s for s in steps if "partition.resident" in s.rules)
        self.assertEqual((before, other), (after, again))

    def test_router_pages_and_c_cursor_have_the_same_population(self):
        groups = []
        for step in sm.history().steps:
            if sm.RULE not in step.rules:
                continue
            start = step.command == "aggregate"
            if start:
                groups.append([])
            page = step.expect.fields["cursor"].fields["firstBatch" if start else "nextBatch"]
            self.assertIs(type(page), SamplePage)
            groups[-1].append(page)
        calls = [s for s in sm.client().steps if s.command == "aggregate" and "rows" in s.expect.fields]
        self.assertEqual(len(groups), 6)
        observed = []
        for pages, step in zip(groups, calls, strict=True):
            sampled = step.expect.fields["rows"]
            self.assertIs(type(sampled), Sample)
            observed.append((len(sampled.population), sampled.count))
            self.assertEqual(sum(p.size for p in pages), sampled.count)
            self.assertEqual([p.members for p in pages], [sampled] * len(pages))
            events = step.expect.fields["events"]
            self.assertEqual(len(events), len(pages))
            self.assertTrue(all(e["database"] == "route_client_samples" for e in events))
            env = {}
            for page in pages:
                check(page, sampled.population[page.offset:page.offset + page.size], env)
        self.assertEqual(observed, [(400, 7), (400, 205), (400, 400), (200, 7), (200, 7), (400, 7)])
        self.assertTrue(all(r["_id"] < 0 for r in groups[3][0].members.population))
        self.assertTrue(all(r["_id"] >= 0 for r in groups[4][0].members.population))

    def test_require_rejection_and_both_owner_postconditions(self):
        h = sm.history()
        bad, = [s for s in h.steps if "sample.invalid_size" in s.rules]
        self.assertEqual(bad.expect.fields["code"], 28747)
        c = next(stable_client.ordinary([sm.client()]))
        self.assertEqual(c.steps[-2].expect.fields["error"].fields["code"], 28747)
        self.assertEqual(len(c.steps[-1].expect.fields["rows"]), 400)
        for program, layer in ((h, "wire"), (c, "client")):
            self.assertEqual(program.profile, replica.SHARDS)
            with self.assertRaisesRegex(ValueError, "two-shard schedule"):
                contract.validate([replace(program, steps=program.steps[:-1])], contract.rulebook(), layer)
