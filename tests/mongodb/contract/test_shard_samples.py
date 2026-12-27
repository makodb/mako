"""Routing changes scope, never the chosen document or unique ID."""

from dataclasses import replace
import unittest

import contract
import run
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
            if sm.RULE not in step.rules or "batchSize" not in step.request.get("cursor", step.request):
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

    def test_two_local_plans_follow_each_merged_draw(self):
        for h in (sm.history(), next(stable_client.ordinary([sm.client()]))):
            sizes = []
            for i, step in enumerate(h.steps, 1):
                if step.command != "explain":
                    continue
                draw = h.steps[i-2]
                body = draw.request.get("command", draw.request)
                self.assertEqual({k: v for k, v in body.items() if k != "$db"},
                                 step.request.get("command", step.request)["explain"])
                sizes.append(body["pipeline"][0]["$sample"]["size"])
                reply = step.expect.fields.get("reply", step.expect)
                self.assertEqual(set(reply.fields["shards"]), {"config", "east"})
                for source in reply.fields["shards"].values():
                    self.assertEqual(source.fields["stages"].random_cursor, sizes[-1] < 10)
                self.assertTrue(run.independent_tail(h, i))
                self.assertFalse(run.independent_tail(h, i-1))
                self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), i))
                other = getattr(step, "review", None)
                self.assertEqual(other is not None, sizes[-1] == 10)
                if other:
                    value = other.expect.fields.get("reply", other.expect)
                    for source in value.fields["shards"].values():
                        self.assertTrue(source.fields["stages"].random_cursor)
            self.assertEqual(sizes, [1, 9, 10, 11, 15, 21])

    def test_only_winning_local_stages_count(self):
        plans = list(sm.local_plans("db", "items"))
        optimized, scan = plans[1].expect, plans[-1].expect
        queue, iterator = {"stage": "QUEUED_DATA"}, {"stage": "MULTI_ITERATOR"}
        winner = {"stage": "OR", "inputStages": [queue, iterator]}

        def shard(plan, stage="$sampleFromRandomCursor", size=1):
            planner = {"namespace": "db.items", "winningPlan": plan, "rejectedPlans": [winner]}
            return {"stages": [{"$cursor": {"queryPlanner": planner}}, {stage: {"size": size}}]}

        success = {"ok": 1.0, "shards": {"east": shard(winner), "config": shard({"queryPlan": winner})}}
        check(optimized, success, {})
        ordinary = shard({"stage": "COLLSCAN"}, "$sample", 21)
        check(scan, {"ok": 1.0, "shards": {"config": ordinary, "east": ordinary}}, {})
        for extra in ({}, {"east": shard(queue)}, {"east": shard(iterator)}, {"east": ordinary},
                      {"east": shard({**queue, "filter": iterator})}, {"east": shard(winner), "spare": {}}):
            with self.assertRaises(Violation):
                check(optimized, {"ok": 1.0, "shards": {"config": shard(winner), **extra}}, {})

    def test_only_one_exact_integer_limit_can_bound_the_local_draw(self):
        from mongo80.terms import LocalSample, Long

        for expected in (True, False):
            size = 9 if expected else 15
            winner = ({"stage": "QUEUED_DATA", "inputStage": {"stage": "MULTI_ITERATOR"}} if expected
                      else {"stage": "COLLSCAN"})
            cursor = {"$cursor": {"queryPlanner": {"namespace": "db.input", "winningPlan": winner}}}
            name = "$sampleFromRandomCursor" if expected else "$sample"
            stages = [cursor, {name: {"size": Long(size)}}]
            pattern = LocalSample("db.input", expected, size)
            for tail in ([], [{"$limit": size}], [{"$limit": Long(size)}]):
                check(pattern, stages + tail, {})
            for scalar in (False, 0, size + 1, float(size), str(size), {"size": size}):
                with self.assertRaises(Violation):
                    check(pattern, stages + [{"$limit": scalar}], {})
            bound = {"$limit": size}
            for malformed in ([cursor, bound, stages[1]], stages + [bound, bound],
                              stages + [{**bound, "$sample": {}}], [cursor, {name: {"size": size+1}}, bound]):
                with self.assertRaises(Violation):
                    check(pattern, malformed, {})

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
