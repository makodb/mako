from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import run
import wire
from mongo80 import dedicated, dedicated_auto as model, owners, replica
from mongo80.terms import Binary, Long, Millis, Unsupported, Violation, check


class AutomaticDrainTests(unittest.TestCase):
    def test_default_drain_has_one_fixed_budget_for_queued_deletions(self):
        plan = model.program("complete")
        step, = [s for s in plan.steps if model.QUEUED in s.rules]
        self.assertFalse(any(model.QUEUED in s.rules for s in model.program("cleanup").steps))
        pending = {"ok": 1, "state": "pendingDataCleanup", "pendingRangeDeletions": 1}
        done = {"ok": 1, "state": "completed", "shard": "config"}
        with patch("wire.observe", side_effect=[pending, pending, done]), patch("wire.time.sleep"), \
                patch("wire.time.monotonic", side_effect=[0, 1021, 1890]):
            wire.exchange(None, 1, step, {})
        with patch("wire.observe", return_value=pending), patch("wire.time.sleep"), \
                patch("wire.time.monotonic", side_effect=[0, 910, 1750, 1920]), \
                self.assertRaisesRegex(TimeoutError, "config shard.*1920 seconds"):
            wire.exchange(None, 1, step, {})
        with patch("wire.observe", return_value={**pending, "dbsToMove": ["shop"]}), \
                self.assertRaises(Violation):
            wire.exchange(None, 1, step, {})

    def test_wait_permits_only_an_unchanged_single_chunk(self):
        def reply(*shards):
            return {"ok": 1, "cursor": {"ns": "config.chunks", "id": Long(0),
                                        "firstBatch": [{"shard": s} for s in shards]}}

        step = model.moved()
        with patch("wire.observe", side_effect=[reply("config"), reply("east")]), patch("wire.time.sleep") as sleep:
            wire.exchange(None, 1, step, {})
            sleep.assert_called_once()
        for rows in ((), ("unknown",), ("config", "east"), ("east", "east")):
            with patch("wire.observe", return_value=reply(*rows)), self.assertRaises(Violation):
                wire.exchange(None, 1, step, {})
        with patch("wire.observe", return_value=reply("config")), patch("wire.time.monotonic", side_effect=[0, 120]), \
                self.assertRaisesRegex(TimeoutError, "draining config"):
            wire.exchange(None, 1, step, {})

    def test_original_uuid_is_checked_in_both_physical_catalogs(self):
        plan, _ = model.recovery()
        calls = [s for s in plan.steps if s.command == "listCollections"]
        self.assertTrue(calls[0].on_member)
        self.assertTrue(all(type(s) is owners.DataStep for s in calls[1:]))
        old = Binary(bytes(range(16)), 4)
        row = {"name": "items", "type": "collection", "info": {"uuid": old}}
        cursor = {"id": Long(0), "ns": calls[0].request["$db"] + ".$cmd.listCollections"}
        for call in calls:
            env = {model.UUID.name: old}
            check(call.expect, {"ok": 1, "cursor": {**cursor, "firstBatch": [row]}}, env)
            for bad in ([], [row, row], [{**row, "info": {"uuid": Binary(bytes(16), 4)}}]):
                with self.assertRaises(Violation):
                    check(call.expect, {"ok": 1, "cursor": {**cursor, "firstBatch": bad}}, env)

    def test_quiet_primary_move_keeps_the_update_and_insert(self):
        for plan in (*model.histories(), *model.recovery()):
            i = plan.steps.index(model.moved())
            commands = [s.command for s in plan.steps]
            self.assertEqual(commands[i-1], "balancerStart")
            self.assertFalse({"moveRange", "moveChunk", "moveCollection", "drop"} & set(commands))
            self.assertLess(i, commands.index("update"))
            self.assertLess(commands.index("update"), commands.index("movePrimary"))
            self.assertLess(commands.index("movePrimary"), max(j for j,c in enumerate(commands) if c == "insert"))
            self.assertIs(type(plan.steps[-1]), owners.DataStep)
            self.assertEqual(plan.steps[-2].expect, plan.steps[-1].expect)
            rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["_id"] for r in rows], [-7, 0, 4, 11, 20])
            self.assertEqual(rows[1]["rank"], 9)
            self.assertEqual(contract.long_replacement(plan), plan.name == "dedicated_auto_complete")
        restart, _ = model.recovery()
        at, = [i for i, s in enumerate(restart.steps) if s.reopen_before]
        self.assertEqual(restart.steps[at].preserve, (model.UUID.name,))
        self.assertEqual(sum(s.command == "update" for s in restart.steps[:at]), 1)
        self.assertTrue(any(s.command == "movePrimary" for s in restart.steps[at:]))
        with self.assertRaises(Unsupported):
            model.program("substitute")

    def test_automatic_migration_always_has_an_isolated_pair(self):
        setup = owners.bootstrap()
        plans = [*model.histories(), *model.recovery()]
        self.assertEqual(list(run.deployment_groups([setup, *plans])),
                         [(replica.SHARDS, [setup, plan]) for plan in plans])
        for p in plans:
            altered = replace(p, steps=tuple(s for s in p.steps if s != model.moved()))
            with self.assertRaisesRegex(ValueError, "two-shard|maintenance"):
                contract.validate([altered], contract.rulebook())

    def test_recipient_requires_the_full_ready_catalog_in_any_order(self):
        _, restart = model.recovery()
        lists = [s for s in restart.steps if s.command == "listIndexes"]
        self.assertTrue(lists[0].on_member)
        self.assertEqual(len(lists), 4)
        self.assertTrue(all(type(s) is owners.DataStep for s in lists[1:]))
        primary = {"name": "_id_", "key": {"_id": 1}}
        rank = {"name": "rank_asc", "key": {"rank": 1}}
        expiry = {"name": "expiry", "key": {"reviewed": 1}, "expireAfterSeconds": 600}
        for step in lists:
            ns = step.request["$db"] + ".items"

            def listing(*entries):
                return {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": list(entries)}}

            check(step.expect, listing(expiry, primary, rank), {})
            for altered in (listing(primary, rank), listing(primary, rank, rank),
                            listing(primary, rank, {**expiry, "expireAfterSeconds": 601}),
                            listing(primary, rank, {**expiry, "expireAfterSeconds": 600.0}),
                            listing(primary, expiry, {**rank, "key": {"rank": -1}}),
                            listing(primary, expiry, {**rank, "hidden": True}),
                            listing(primary, expiry, {**rank, "sparse": True}),
                            listing(primary, expiry, {**rank, "unique": True}),
                            listing(primary, expiry, {**rank, "expireAfterSeconds": 60})):
                with self.assertRaises(Violation):
                    check(step.expect, altered, {})

    def test_donor_wait_observes_the_delay_at_creation(self):
        plan = model.program("cleanup")
        setup, read, increase, revert = [s for s in plan.steps if s.command == "getParameter"]
        for s, seconds in zip((setup, read, increase, revert), (900, 15, 240, 15), strict=True):
            self.assertTrue(s.on_member)
            check(s.expect, {"ok": 1, model.DELAY: seconds}, {})
            with self.assertRaises(Violation):
                check(s.expect, {"ok": 1, model.DELAY: seconds + 1}, {})
        start, end = [s for s in plan.steps if model.CLOCK in s.rules]
        barrier, = [s for s in plan.steps if model.ORPHANS in s.rules]
        self.assertTrue(start.on_member and end.on_member and barrier.on_member)
        self.assertEqual(barrier.command, "cleanupOrphaned")
        commands = [s.command for s in plan.steps]
        i = commands.index("balancerStart")
        self.assertEqual(plan.steps[i-1], start)
        self.assertEqual(plan.steps[i+1], model.moved())
        self.assertEqual(plan.steps[i+3:i+6], (increase, barrier, end))
        env = {}
        check(start.expect, {"ok": 1, "localTime": Millis(1000)}, env)
        with self.assertRaises(Violation):
            check(end.expect, {"ok": 1, "localTime": Millis(15999)}, env)
        check(end.expect, {"ok": 1, "localTime": Millis(16000)}, env)
        with self.assertRaises(Unsupported):
            list(model.parameter(0, change=True))

    def test_cleanup_timeout_restores_the_connection_budget_even_on_failure(self):
        connection = unittest.mock.Mock()
        connection.gettimeout.return_value = 10
        step, = [s for s in model.program("cleanup").steps if model.ORPHANS in s.rules]
        with patch("wire.receive", side_effect=TimeoutError), self.assertRaises(TimeoutError):
            wire.completion(connection, 42, step)
        self.assertEqual([c.args for c in connection.settimeout.call_args_list], [(120,), (10,)])

    def test_hinted_range_contains_modified_and_new_keys_across_restart(self):
        _, plan = model.recovery()
        probes = [(i, s) for i, s in enumerate(plan.steps) if "hint" in s.request]
        self.assertTrue(all(s.request["hint"] == "rank_asc" and model.INDEX in s.rules for _, s in probes))
        self.assertEqual([[r["_id"] for r in s.expect.fields["cursor"].fields["firstBatch"]]
                          for _, s in probes], [[4], [4], [0, 4], [0, 4, 11]])
        at, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        self.assertLess(probes[1][0], at)
        self.assertLess(at, probes[2][0])
        with self.assertRaises(Unsupported):
            model.program("complete", indexed=True)
