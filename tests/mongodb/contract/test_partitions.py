from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, partitions, replica, routing
from mongo80.terms import Long, Unsupported, Violation, check


def rows(step):
    cursor = step.expect.fields["cursor"].fields
    return cursor.get("firstBatch", cursor.get("nextBatch"))


def reply(step, docs):
    key = "firstBatch" if step.command == "find" else "nextBatch"
    return {"ok": 1.0, "cursor": {"id": Long(0), "ns": step.request["$db"] + ".items", key: docs}}


class PartitionTests(unittest.TestCase):
    def test_only_the_selected_half_open_interval_moves(self):
        for selector in ({"bounds": (0, 20)}, {"point": 0}, {"point": 19}):
            p = partitions.Intervals(routing.SHARD)
            p.split(20)
            p.split(0)
            key, accepted = p.move("missing", **selector)
            self.assertFalse(accepted)
            self.assertEqual(p.shards, ["config"] * 3)
            self.assertEqual(p.move(owners.SHARD, **selector), (key, True))
            self.assertEqual([p.owner(k) for k in (-1, 0, 19, 20)], ["config", "east", "east", "config"])
            p.split(10)
            self.assertEqual(p.shards, ["config", "east", "east", "config"])

    def test_checks_are_atomic_on_rejected_bounds(self):
        p = partitions.Intervals(routing.SHARD)
        p.split(0)
        p.split(20)
        for selector in ({}, {"point": True}, {"bounds": (0, 20), "point": 4},
                         {"bounds": (0, 19)}, {"bounds": (-1, 20)}, {"bounds": (20, 0)}):
            with self.assertRaises(Unsupported):
                p.move(owners.SHARD, **selector)
        with self.assertRaises(Unsupported):
            p.split(0)
        self.assertEqual(p.cuts, [0, 20])
        self.assertEqual(p.shards, ["config"] * 3)

    def test_catalog_and_member_reads_require_exclusive_ownership(self):
        for plan in partitions.histories():
            catalog = [rows(s) for s in plan.steps if s.request.get("find") == "chunks"]
            self.assertEqual([r[0]["shard"] for r in catalog if "min" in r[0]], ["config", "east", "east"])
            a, b, left, right, newer, later = [s for s in plan.steps if "partition.resident" in s.rules]
            self.assertEqual((len(rows(a)), len(rows(b))), (11, 0))
            self.assertTrue(left.on_member)
            self.assertIsInstance(right, owners.DataStep)
            self.assertEqual([r["_id"] for r in rows(left)], [-7, -1, 20, 21, 35])
            self.assertEqual([r["_id"] for r in rows(right)], [0, 1, 4, 10, 11, 19])
            self.assertEqual([r["_id"] for r in rows(newer)], [-7, -1, 20, 21, 24])
            self.assertEqual([r["_id"] for r in rows(later)], [0, 1, 10, 11, 18, 19])
            for wrong in (rows(left) + rows(right)[:1], rows(left)[1:]):
                with self.assertRaises(Violation):
                    check(left.expect, reply(left, wrong), {})

    def test_global_order_and_page_boundaries(self):
        for plan in partitions.histories():
            selected = [s for s in plan.steps if s.request.get("limit") == 6]
            self.assertEqual(len(selected), 2)
            for step in selected:
                docs = rows(step)
                self.assertEqual(len(docs), 6)
                self.assertEqual(docs, sorted(docs, key=lambda r: (-r["rank"], r["_id"])))
                self.assertTrue(all(set(r) == {"_id", "rank"} for r in docs))
                self.assertEqual({0 <= r["_id"] < 20 for r in docs}, {False, True})
            first, last = [s for s in plan.steps if s.command == "getMore" and len(rows(s)) == 3]
            self.assertEqual([r["_id"] for r in rows(first)], [20, 21, 35])
            self.assertEqual([r["_id"] for r in rows(last)], [20, 21, 24])
            check(last.expect, reply(last, rows(last)), {})
            with self.assertRaises(Violation):
                check(last.expect, reply(last, rows(last)[1:]), {})

    def test_moves_require_an_isolated_owned_cluster_and_blocking_cleanup(self):
        groups = list(run.deployments(run.selected("partitions", None)))
        self.assertEqual(len(groups), 2)
        for profile, (setup, plan) in groups:
            self.assertEqual((profile, setup), (replica.SHARDS, owners.bootstrap()))
            i, = [i for i, s in enumerate(plan.steps) if "partition.move" in s.rules]
            step = plan.steps[i]
            self.assertTrue(step.request["_waitForDelete"])
            forged = replace(step, request={**step.request, "_waitForDelete": False})
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([replace(plan, steps=(*plan.steps[:i], forged, *plan.steps[i+1:]))],
                                  contract.rulebook())
