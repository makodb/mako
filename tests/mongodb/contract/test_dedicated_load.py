from dataclasses import replace
import unittest

import contract
from mongo80 import dedicated, dedicated_load as model, owners, replica, routing
from mongo80.terms import Long, Unsupported, Violation, WallDelay, check
import run


class ConfigDrainTests(unittest.TestCase):
    def test_names_and_counts_are_exact_at_each_barrier(self):
        db, left, right = "route_d", "route_d.items", "route_d.scratch"
        both = ("items", "scratch")
        with self.assertRaises(Unsupported):
            model.outstanding(db, ("items", "items"))
        started = model.outstanding(db, both, start=True)
        fields = {"ok": 1, "state": "started", "shard": routing.SHARD,
                  "dbsToMove": [db], "collectionsToMove": [right, left]}
        check(started.expect, fields, {})
        for bad in ([right], [left, left], [], [right, left, "other.data"]):
            with self.assertRaises(Violation):
                check(started.expect, {**fields, "collectionsToMove": bad}, {})
        pending = model.outstanding(db, both)
        remaining = {"collectionsToMove": Long(2), "dbs": 1, "jumboChunks": 0, "chunks": Long(3)}
        current = {**fields, "state": "ongoing", "remaining": remaining}
        check(pending.expect, current, {})
        for k, wrong in (("dbs", 0), ("collectionsToMove", 2.0), ("collectionsToMove", 1),
                         ("chunks", -1), ("jumboChunks", 1)):
            with self.assertRaises(Violation):
                check(pending.expect, {**current, "remaining": {**remaining, k: wrong}}, {})
        one = model.outstanding(db, ("items",))
        with self.assertRaises(Violation):
            check(one.expect, current, {})
        check(one.expect, {**current, "collectionsToMove": [left],
                           "remaining": {**remaining, "collectionsToMove": 1}}, {})

    def test_move_is_sequential_and_timed(self):
        for restart in (False, True):
            move = model.program(True, restart=restart)
            self.assertTrue(contract.long_replacement(move))
            i, = [n for n, step in enumerate(move.steps) if step.command == "moveCollection"]
            start, copy, end, metadata = move.steps[i-1:i+3]
            self.assertEqual(start.command, "hello")
            self.assertEqual(copy.request["toShard"], owners.SHARD)
            self.assertEqual(copy.start_before, 0)
            self.assertEqual(end.command, "hello")
            delay = end.expect.fields["localTime"]
            self.assertIs(type(delay), WallDelay)
            self.assertEqual(delay.initial.name, start.expect.fields["localTime"].name)
            self.assertEqual(delay.milliseconds, 300_000)
            self.assertEqual(metadata.request["filter"]["_id"], copy.request["moveCollection"])
            self.assertEqual([s.request["drop"] for s in move.steps if s.command == "drop"], ["scratch"])
            pending, = [n for n, s in enumerate(move.steps) if "dedicated.blocked" in s.rules]
            self.assertGreater(pending, i)
            self.assertEqual(move.steps[pending+2].command, "movePrimary")
            self.assertIs(type(move.steps[-1]), owners.DataStep)
            self.assertEqual(move.steps[-1].expect, move.steps[-2].expect)
            rows = move.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([(r["_id"], r["v"]) for r in rows],
                             [(i, 10*i + (7 if i == 3 else 0)) for i in range(1, 8)])

    def test_restart_preserves_migration_progress(self):
        for move, plan in zip((False, True), model.recovery(), strict=True):
            i, = [n for n, s in enumerate(plan.steps) if s.reopen_before]
            self.assertEqual([s.command for s in plan.steps[i-2:i]], ["fsync"] * 2)
            before, after = plan.steps[:i], plan.steps[i:]
            self.assertEqual(sum(s.command == "moveCollection" for s in before), int(move))
            self.assertFalse(any(s.command == "moveCollection" for s in after))
            self.assertEqual(sum("dedicated.loaded_pending" in s.rules for s in after), int(not move))
            self.assertEqual(sum("dedicated.blocked" in s.rules for s in after), 1)
            self.assertFalse(any(s.command == "movePrimary" for s in before))

    def test_isolated_cluster_and_no_maintenance_shortcut(self):
        setup = owners.bootstrap()
        plans = [*model.histories(), *model.recovery()]
        self.assertEqual(list(run.deployment_groups([setup, *plans])),
                         [(replica.SHARDS, [setup, p]) for p in plans])
        for plan in plans:
            self.assertIs(contract.long_replacement(plan), any(s.command == "moveCollection" for s in plan.steps))
            stages = [s for s in plan.steps if s.command == dedicated.COMMAND]
            self.assertIsNotNone(stages[-1].pending)
            self.assertTrue(all(s.pending is None for s in stages[:-1]))
            altered = replace(plan, steps=tuple(s for s in plan.steps if s.command != "movePrimary"))
            with self.assertRaisesRegex(ValueError, "two-shard|maintenance"):
                contract.validate([altered], contract.rulebook())
