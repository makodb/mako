import unittest

import contract
import ledger
import run
from mongo80 import fields, range_cases, replica
from mongo80.ranges import Chunks, Zones
from mongo80.terms import Long, Unsupported, Violation, check


class RangeTests(unittest.TestCase):
    def test_hashed_bounds_use_a_fixed_median_and_reject_stale_endpoints(self):
        plans = {h.name: h for h in range_cases.histories()}
        for label, median in (("zero", 4854801880128277513), ("max", 1143184177162245883)):
            steps = plans["place_bounds_" + label].steps
            checks = [s for s in steps if "chunk.partition" in s.rules]
            splits = [s for s in steps if s.command == "split"]
            self.assertEqual([s.expect.fields["ok"].value for s in splits], [0, 1, 0])
            self.assertEqual(splits[0].request, splits[2].request)
            first, split, rejected, merged = [s.expect.fields["cursor"].fields["firstBatch"] for s in checks]
            self.assertEqual(first, merged)
            self.assertEqual(split, rejected)
            self.assertEqual(len(first), 1)
            self.assertEqual(len(split), 2)
            self.assertEqual(split[0]["max"], split[1]["min"])
            check(split[0]["max"], {"code": Long(median)}, {})
            for wrong in (median, Long(median + 1)):
                with self.assertRaises(Violation):
                    check(split[1]["min"], {"code": wrong}, {})

    def test_hashed_clear_requires_bounds_even_without_a_jumbo_chunk(self):
        case = next(h for h in range_cases.histories() if h.name == "place_chunks_hashed")
        step, = (s for s in case.steps if "chunk.clear_hashed" in s.rules)
        self.assertEqual(step.request["find"], {"code": 4})
        check(step.expect, {"ok": 0, "code": 72}, {})
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 1}, {})

    def test_adjacent_and_disjoint_intervals_exclude_upper_bound(self):
        z = Zones("adjacent")
        for name in ("North", "South"):
            z.add(name)
        z.update(5, 10, "North")
        z.update(10, 20, "South")
        z.update(30, 40, "South")
        self.assertEqual([z.lookup(i) for i in (4, 5, 9, 10, 19, 20, 30, 40)],
                         [None, "North", "North", "South", "South", None, "South", None])
        for low, high in ((8, 22), (6, 8), (15, 31), (1, 6), (-10, 45)):
            z.update(low, high, "North")
            self.assertIn("zone.overlap", z.m.steps[-1].rules)
        self.assertEqual(len(z.ranges), 3)
        with self.assertRaises(Unsupported):
            z.update(10, 10, "North")
        with self.assertRaises(Unsupported):
            z.update(1, False, "South")

    def test_membership_and_range_lifetimes_are_distinct(self):
        z = Zones("references")
        z.update(0, 2, "East")
        self.assertFalse(z.ranges)
        self.assertIn("zone.unknown", z.m.steps[-1].rules)
        z.add("East")
        z.update(0, 2, "East")
        z.update(0, 3, None)
        self.assertEqual(z.lookup(1), "East")
        self.assertIn("zone.unmatched", z.m.steps[-1].rules)
        z.remove("East")
        self.assertIn("zone.referenced", z.m.steps[-2].rules)
        self.assertEqual(z.members, {"East"})
        z.update(0, 2, None)
        self.assertIsNone(z.lookup(1))
        self.assertEqual(z.members, {"East"})
        z.remove("East")
        self.assertFalse(z.members)

    def test_membership_requires_complete_unique_zone_names(self):
        z = Zones("tags")
        z.add("First")
        z.add("Second")
        env = {"configConnection": "specRS/localhost:11111"}
        row = {"_id": "config", "host": env["configConnection"], "state": 1}
        query = z.m.steps[-1].expect
        check(query, {"ok": 1, "shards": [{**row, "tags": ["Second", "First"]}]}, env)
        for extra in ({}, {"tags": ["First"]}, {"tags": ["First", "First"]}, {"tags": ["First", "Second", "Third"]}):
            with self.assertRaises(Violation):
                check(query, {"ok": 1, "shards": [{**row, **extra}]}, env)
        z.remove("First")
        z.remove("Second")
        for extra in ({}, {"tags": []}):
            check(z.m.steps[-1].expect, {"ok": 1, "shards": [{**row, **extra}]}, env)

    def test_string_table_label_has_an_explicit_null_deletion_form(self):
        _, command = ledger.options(range_cases.histories(), "updateZoneKeyRange")
        zone = next(f for f in command["updateZoneKeyRange"]["fields"] if f["path"] == "zone")
        self.assertEqual((zone["typeLabel"], zone["typeRule"]), ("string", "zone.unbind"))
        for value in ("East", None):
            self.assertTrue(fields.compatible(zone["effectiveType"], value))
        for value in (0, Long(0), False, []):
            self.assertFalse(fields.compatible(zone["effectiveType"], value))

    def test_interior_merge_removes_only_the_selected_cuts(self):
        p = Chunks("cuts")
        for x in (10, -10, 20, 0, 30):
            p.split(x)
        p.merge(0, 19)
        self.assertIn("chunk.endpoint", p.m.steps[-1].rules)
        self.assertEqual(p.cuts, {-10, 0, 10, 20, 30})
        p.merge(0, 30)
        self.assertEqual(p.cuts, {-10, 0, 30})
        p.merge(10, 30)
        self.assertIn("chunk.endpoint", p.m.steps[-1].rules)
        p.split(10)
        self.assertEqual(p.cuts, {-10, 0, 10, 30})
        with self.assertRaises(Unsupported):
            p.split(10)
        with self.assertRaises(Unsupported):
            p.merge(10, 30)
        with self.assertRaises(Unsupported):
            p.merge_all(4)

    def test_median_is_local_to_the_selected_chunk(self):
        p = Chunks("local")
        p.median(1)
        self.assertIn("chunk.empty", p.m.steps[-1].rules)
        self.assertFalse(p.cuts)
        p.split(10)
        p.insert((1, -2), (2, -1), (3, 0), (4, 10), (5, 12), (6, 16))
        p.median(10)
        self.assertEqual(p.cuts, {10, 12})
        with self.assertRaises(Unsupported):
            p.median(12)
        p.median(-2)
        self.assertEqual(p.cuts, {-1, 10, 12})

    def test_isolate_all_cluster_mutations_including_c_histories(self):
        plans = run.selected("ranges", None)
        self.assertCountEqual([h.name for h in plans[1:]],
                              [h.name for h in [*range_cases.histories(), *range_cases.clients()]])
        for profile, group in run.deployments(plans):
            self.assertEqual(profile, replica.ROUTER)
            self.assertEqual(group[0].name, replica.ROUTER_INIT)
            if any(s.command in ("balancerStop", "addShardToZone", "removeShardFromZone", "updateZoneKeyRange")
                   for h in group for s in h.steps):
                self.assertEqual(len(group), 2)
        clients = [s for h in contract.compile_plans("ranges") if "api" in h.steps[0].request for s in h.steps]
        calls = [s for s in clients if s.command == "updateZoneKeyRange"]
        self.assertTrue(any(s.request["command"]["zone"] is None for s in calls))
        self.assertTrue(all(s.request["database"] == "admin" for s in calls))
        self.assertTrue(any(s.command == "mergeChunks" for s in clients))
