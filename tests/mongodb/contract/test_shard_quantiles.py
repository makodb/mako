from collections import Counter
from dataclasses import replace
import unittest

import contract
from mongo80 import owners, routing, shard_quantiles as ranks
from mongo80.terms import Violation, check


class MergedRankTests(unittest.TestCase):
    def test_split_placement_and_half_open_boundaries(self):
        setup, segments = ranks.setup("route_split_ranks", "items")
        self.assertEqual(segments.cuts, [-100, 0, 100])
        self.assertEqual([segments.owner(i) for i in (-100, -1, 0, 100)], [routing.SHARD] * 2 + [owners.SHARD] * 2)
        self.assertEqual([s.request["find"] for s in setup if s.command == "moveChunk"], [{"_id": 50}, {"_id": 150}])
        self.assertTrue(all(s.request["_waitForDelete"] for s in setup if s.command == "moveChunk"))
        for case in ranks.SAMPLES:
            rows = ranks.sample(case)
            self.assertEqual([r["_id"] for r in rows], list(range(-200, 200)))
            for member in (routing.SHARD, owners.SHARD):
                slices = Counter(r["part"] for r in rows if segments.owner(r["_id"]) == member)
                self.assertEqual(slices, {n: 8 for n in range(25)})

    def test_rank_is_over_the_union_and_counts_all_rows(self):
        for case, value in (("overlap", 230), ("local", -21), ("remote", 180), ("empty", None)):
            plan = ranks.history(case)
            query, groups, invalid = (s for s in plan.steps if s.command == "aggregate")
            batch = query.expect.fields["cursor"].fields["firstBatch"]
            expected = [{"_id": None, "n": 400, "quantiles": [value]}]
            check(batch, expected, {})
            with self.assertRaises(Violation):
                check(batch, [{**expected[0], "n": 200}], {})
            if case == "overlap":
                for wrong in (180, 250, 215):
                    with self.assertRaises(Violation):
                        check(batch, [{**expected[0], "quantiles": [wrong]}], {})
            self.assertIn("rank.invalid", invalid.rules)
            with self.assertRaises(Violation):
                check(invalid.expect, {"ok": 1}, {})
            self.assertEqual(groups.request["cursor"], {"batchSize": 7})

    def test_every_group_survives_the_wire_and_c_batches(self):
        for case in ranks.SAMPLES:
            plan = ranks.history(case)
            replies = [s.expect.fields["cursor"].fields for s in plan.steps if "rank.merge" in s.rules][1:]
            batches = [r.get("firstBatch", r.get("nextBatch")) for r in replies]
            self.assertEqual(list(map(len, batches)), [7, 7, 7, 4])
            rows = [row for batch in batches for row in batch]
            self.assertEqual([r["_id"] for r in rows], list(range(25)))
            self.assertEqual([r["n"] for r in rows], [16] * 25)
            call = ranks.client(case).steps[-1]
            events = call.expect.fields["events"]
            self.assertEqual([e["name"] for e in events], ["aggregate"] + ["getMore"] * 3)
            self.assertTrue(all(e["database"] == call.request["database"] for e in events))
            if case == "overlap":
                for row in (rows[0], call.expect.fields["rows"][0]):
                    check(row, {"_id": 0, "n": 16, "center": 81, "quantiles": [226, 81, 6, 226]}, {})

    def test_unchanged_pair_after_invalid_request_and_schedule_integrity(self):
        plan = ranks.history("overlap")
        before, moved, after, again = (s for s in plan.steps if "partition.resident" in s.rules)
        self.assertTrue(before.on_member)
        self.assertIs(type(moved), owners.DataStep)
        self.assertEqual((before, moved), (after, again))
        for s in (before, moved):
            docs = s.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(len(docs), 200)
            with self.assertRaises(Violation):
                check(docs, [docs[1], *docs[1:]], {})
        with self.assertRaisesRegex(ValueError, "two-shard schedule"):
            contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook())
