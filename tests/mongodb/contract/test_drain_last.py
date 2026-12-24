"""Donor membership, placement, deletion and the balancer are independent observations."""

from dataclasses import replace
import unittest

import run
import wire
from mongo80 import drain_last as drain, jumbo, owners, routing
from mongo80.terms import Long, Unsupported, Violation, check


class LastChunk(unittest.TestCase):
    def test_ordinary_and_indivisible_intervals_have_separate_release_points(self):
        for marked, plan in zip((False, True), drain.histories(), strict=True):
            cold, hot = [s for s in plan.steps if s.command == "moveChunk"]
            self.assertNotIn("forceJumbo", cold.request)
            self.assertEqual(cold.request["to"], owners.SHARD)
            self.assertEqual(hot.request["to"], routing.SHARD)
            self.assertEqual(cold.request["find"], hot.request["find"])
            self.assertTrue(cold.request["_waitForDelete"] and hot.request["_waitForDelete"])
            self.assertEqual(hot.request.get("forceJumbo"), True if marked else None)
            before = plan.steps[:plan.steps.index(hot)]
            after = plan.steps[plan.steps.index(hot) + 1:]
            self.assertEqual([s.command for s in before[-4:]], ["balancerStatus", "find", "removeShard", "listShards"])
            self.assertEqual(before[-3], jumbo.observe(marked, owner=owners.SHARD))
            self.assertEqual(before[-2], drain.work(marked))
            self.assertEqual(after[0], drain.placement_map(routing.SHARD))
            self.assertEqual(after[4], drain.stopped())
            self.assertEqual(after[5].command, "removeShard")
            self.assertNotIn("clearJumboFlag", (s.command for s in plan.steps))
            if marked:
                self.assertIn(jumbo.observe(True, owner=owners.SHARD, wait=True), before)
                self.assertEqual(after[5], drain.completion())
                self.assertEqual(after[6], drain.stopped())
                self.assertEqual(after[7].review.rule, "drain.retained")
                self.assertEqual(after[8].command, "balancerStart")
            else:
                self.assertIn("owners.wait_balancer", after[5].rules)
                self.assertEqual(after[7].command, "balancerStart")
        with self.assertRaises(Unsupported):
            drain.last_chunk(1)
        with self.assertRaises(Unsupported):
            drain.move("db.items", owners.SHARD, force=True)

    def test_stop_and_work_counts_are_required_before_moving(self):
        check(drain.stopped().expect, {"ok": 1, "mode": "off", "inBalancerRound": False}, {})
        for mode, active in (("off", True), ("full", False), ("full", True)):
            with self.assertRaises(Violation):
                check(drain.stopped().expect, {"ok": 1, "mode": mode, "inBalancerRound": active}, {})
        for marked in (False, True):
            counts = {"chunks": Long(1), "jumboChunks": Long(int(marked)), "dbs": 0, "collectionsToMove": 0}
            reply = {"ok": 1, "state": "ongoing", "remaining": counts}
            check(drain.work(marked).expect, reply, {})
            for name in counts:
                with self.assertRaises(Violation):
                    other = {**counts, name: 1 - counts[name]}
                    check(drain.work(marked).expect, {**reply, "remaining": other}, {})
            with self.assertRaises(Violation):
                check(drain.completion().pending, reply, {})

    def test_membership_compares_the_same_listing_without_external_bindings(self):
        step, = (s for s in drain.last_chunk(True).steps if s.review)
        main = {"_id": routing.SHARD, "host": "cfg/localhost:27017", "state": 1}
        donor = {"_id": owners.SHARD, "host": "rs/localhost:27018", "state": 1, "draining": True}
        removed = {"ok": 1, "shards": [main]}
        retained = {"ok": 1, "shards": [donor, main]}
        env = {routing.CONFIG.name: main["host"]}
        self.assertTrue(wire.comparison(step.review, retained))
        self.assertFalse(wire.comparison(step.review, removed))
        check(step.expect, removed, env)
        with self.assertRaises(Violation):
            check(step.expect, retained, env)
        for wrong in ({"draining": False}, {"_id": routing.SHARD}, {"state": 0}, {"host": ""}):
            self.assertFalse(wire.comparison(step.review, {"ok": 1, "shards": [main, {**donor, **wrong}]}))

    def test_readback_only_follows_the_exact_paused_poll(self):
        plan = drain.last_chunk(False)
        index, = [i for i, s in enumerate(plan.steps, 1) if "owners.wait_balancer" in s.rules]
        self.assertEqual([i for i in range(1, len(plan.steps)) if run.independent_tail(plan, i)], [index])
        for bad in (replace(plan, steps=plan.steps[:-1]), replace(plan, steps=plan.steps[1:]),
                    replace(plan, name=drain.JUMBO)):
            self.assertFalse(run.independent_tail(bad, index))

    def test_copy_checks_distinguish_the_donor_and_recipient(self):
        for plan in drain.histories():
            reads = [s for s in plan.steps if "drain.copies" in s.rules]
            self.assertEqual(len(reads), 6)
            self.assertEqual([type(s) is owners.DataStep for s in reads], [False, False, True] * 2)
            self.assertEqual([s.on_member for s in reads], [False, True, False] * 2)
            rows = [s.expect.fields["cursor"].fields["firstBatch"] for s in reads]
            self.assertTrue(rows[0])
            self.assertEqual(rows, [rows[0], [], rows[0], rows[0], rows[0], []])
