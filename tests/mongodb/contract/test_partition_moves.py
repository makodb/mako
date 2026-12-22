from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, partition_moves as moves, replica
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def records(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


def placements(plan, rule):
    for i, step in enumerate(plan.steps):
        if rule in step.rules:
            yield i, next(s for s in plan.steps[i+1:] if s.request.get("find") == "chunks")


class SuccessiveMoveTests(unittest.TestCase):
    def test_moving_outer_and_final_chunks_preserves_inner_placement(self):
        for choice, owners_after in (("left", ["east", "east", "config"]),
                                     ("right", ["config", "east", "east"])):
            plan = moves.program(choice)
            first, last = list(placements(plan, "partition.expand"))
            for (i, snapshot), expected in ((first, owners_after), (last, ["east"] * 3)):
                self.assertEqual([r["shard"] for r in records(snapshot)], expected)
                self.assertIs(plan.steps[i].request["_waitForDelete"], True)
            final = [s for s in plan.steps[last[0]:] if "partition.resident" in s.rules]
            self.assertEqual(len(final), 6)
            self.assertTrue(all(not records(s) for s in final[::2]))
            for s in final[1::2]:
                self.assertIs(type(s), owners.DataStep)
            rows = records(final[-1])
            self.assertEqual([r["_id"] for r in rows], [-7, -1, 0, 1, 4, 10, 11, 19, 20, 21, 27, 35])
            self.assertEqual(rows[2]["rank"], 9)
            self.assertEqual(rows, records(plan.steps[-1]))
        _, whole = next(placements(moves.program("whole"), "partition.expand"))
        self.assertEqual(records(whole), [{"shard": "east"}])

    def test_repair_requires_the_same_move_after_adding_the_missing_index(self):
        plan = moves.program("repair")
        (i, original), = placements(plan, "partition.missing_index")
        j, after = next(placements(plan, "partition.expand"))
        self.assertEqual(plan.steps[i].request, plan.steps[j].request)
        self.assertEqual(records(original), [{"shard": s} for s in ("config", "east", "config")])
        self.assertEqual(records(after), [{"shard": s} for s in ("config", "east", "east")])
        add, = [s for s in plan.steps[i:j] if s.command == "createIndexes"]
        self.assertIs(type(add), owners.DataStep)
        check(plan.steps[i].expect, {"ok": 0}, {})
        with self.assertRaises(Violation):
            check(plan.steps[i].expect, {"ok": 1}, {})

    def test_every_owner_keeps_the_original_uuid_across_restart(self):
        plan = moves.recovery()
        reopened, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        first, second = [i for i, _ in placements(plan, "partition.expand")]
        self.assertLess(first, reopened)
        self.assertLess(reopened, second)
        self.assertEqual(plan.steps[reopened].preserve, ("partitionId",))
        reads = [s for s in plan.steps[reopened:second] if "partition.identity" in s.rules]
        self.assertEqual(len(reads), 2)
        self.assertTrue(reads[0].on_member)
        self.assertIs(type(reads[1]), owners.DataStep)
        saved = Binary(bytes(range(16)), 4)
        for s in reads:
            row = {"name": "items", "type": "collection", "info": {"uuid": saved}}
            cursor = {"id": Long(0), "ns": s.request["$db"] + ".$cmd.listCollections", "firstBatch": [row]}
            check(s.expect, {"ok": 1, "cursor": cursor}, {"partitionId": saved})
            with self.assertRaises(Violation):
                check(s.expect, {"ok": 1, "cursor": cursor}, {"partitionId": Binary(bytes(16), 4)})

    def test_only_known_blocking_sequences_get_a_fresh_deployment(self):
        programs = [*moves.histories(), moves.recovery()]
        setup = owners.bootstrap()
        self.assertEqual(list(run.deployments([setup, *programs])),
                         [(replica.SHARDS, [setup, p]) for p in programs])
        for plan in programs:
            altered = replace(plan, steps=tuple(s for s in plan.steps if "partition.identity" not in s.rules))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([altered], contract.rulebook())
        for name in ("invalid", "repair2"):
            with self.assertRaises(Unsupported):
                moves.program(name)
        state = moves.Transfer("left")
        with self.assertRaises(Unsupported):
            state.move(11)
        with self.assertRaises(Unsupported):
            state.finish()
