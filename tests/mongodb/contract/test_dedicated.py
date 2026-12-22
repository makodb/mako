from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import dedicated as model, owners, replica, routing
from mongo80.terms import Long, Unsupported, Violation, check
import run
import wire


class DedicatedConfigTests(unittest.TestCase):
    env = {"configConnection": "specRS/localhost:21301", "dataConnection": "dataRS/localhost:21303"}
    config = {"_id": "config", "host": env["configConnection"], "state": 1}
    east = {"_id": "east", "host": env["dataConnection"], "state": 1}

    def test_distinguish_membership_phases(self):
        with self.assertRaises(Unsupported):
            model.members("unregistered")
        draining = {**self.config, "draining": True}
        choices = {"draining": [draining, self.east], "only": [self.east], "restore": [self.config, self.east]}
        for name, rows in choices.items():
            pattern = model.listing(name).expect
            check(pattern, {"ok": 1, "shards": rows[::-1]}, dict(self.env))
            for wrong in [[], [self.config], [*rows, self.east],
                          [{**r, "host": "wrong"} for r in rows],
                          [*rows[:-1], {**self.east, "draining": True}],
                          *(v for k, v in choices.items() if k != name)]:
                with self.assertRaises(Violation):
                    check(pattern, {"ok": 1, "shards": wrong}, dict(self.env))
        cursor = {"ns": "config.shards", "id": Long(0), "firstBatch": [self.east]}
        check(model.catalog().expect, {"ok": 1, "cursor": cursor}, dict(self.env))
        with self.assertRaises(Violation):
            check(model.catalog().expect, {"ok": 1, "cursor": {**cursor, "firstBatch": [self.config]}}, dict(self.env))

    def test_database_blocks_completion_and_internal_chunks_can_drain(self):
        plan = model.program("primary")
        begin, blocked, finish = [s for s in plan.steps if s.command == model.COMMAND]
        db, = begin.expect.fields["dbsToMove"]
        done = {"ok": 1, "state": "completed", "shard": "config"}
        counts = {"chunks": Long(2), "jumboChunks": 0, "collectionsToMove": 0, "dbs": 1}
        waiting = {"ok": 1, "state": "ongoing", "dbsToMove": [db], "remaining": counts}
        check(blocked.expect, waiting, {})
        for wrong in (done, {**waiting, "dbsToMove": []}, {**waiting, "remaining": {**counts, "dbs": 0}}):
            with self.assertRaises(Violation):
                check(blocked.expect, wrong, {})
        empty = {**waiting, "dbsToMove": [], "remaining": {**counts, "dbs": 0}}
        with patch.object(wire, "observe", side_effect=[empty, done]) as observe, patch("wire.time.sleep"):
            wire.exchange(None, 3, finish, {})
            self.assertEqual(observe.call_count, 2)
        for wrong in (waiting, {**done, "shard": owners.SHARD}, {**empty, "dbsToMove": [db]},
                      *(dict(empty, remaining={**empty["remaining"], k: v}) for k, v in
                        (("chunks", -1), ("chunks", False), ("jumboChunks", 1), ("collectionsToMove", 1)))):
            with patch.object(wire, "observe", return_value=wrong) as observe, self.assertRaises(Violation):
                wire.exchange(None, 3, finish, {})
            observe.assert_called_once()

    def test_cleanup_is_a_wait_state_and_cannot_restore_a_blocked_primary(self):
        step = model.completion()
        done = {"ok": 1, "state": "completed", "shard": "config"}
        cleanup = {"ok": 1, "state": "pendingDataCleanup"}
        progress = {**cleanup, "pendingRangeDeletions": Long(2), "firstNonEmptyCollection": "shop.items"}
        with patch.object(wire, "observe", side_effect=[progress, cleanup, done]) as observe, patch("wire.time.sleep"):
            wire.exchange(None, 1, step, {})
            self.assertEqual(observe.call_count, 3)
        with self.assertRaises(Violation):
            check(step.expect, progress, {})
        for extra in ({"pendingRangeDeletions": -1}, {"pendingRangeDeletions": True},
                      {"dbsToMove": ["shop"]}, {"collectionsToMove": ["shop.items"]},
                      {"remaining": {"chunks": 1}}, {"ok": 0}, {"state": "other"}):
            with self.assertRaises(Violation):
                check(step.pending, {**cleanup, **extra}, {})

    def test_only_valid_cleanup_can_use_the_single_range_deletion_window(self):
        step = model.completion()
        active = {"ok": 1, "state": "ongoing", "remaining": {
            "chunks": 1, "jumboChunks": 0, "dbs": 0, "collectionsToMove": 0}}
        cleanup = {"ok": 1, "state": "pendingDataCleanup"}
        done = {"ok": 1, "state": "completed", "shard": "config"}
        with patch.object(wire, "observe", side_effect=[cleanup, cleanup, done]), \
                patch("wire.time.monotonic", side_effect=[0, 1, 901]), patch("wire.time.sleep") as sleep:
            wire.exchange(None, 1, step, {})
            self.assertEqual([c.args for c in sleep.call_args_list], [(1,), (1,)])
        for replies, times, bound in (([active], [0, 30], 30), ([cleanup, cleanup], [0, 20, 1020], 1020)):
            with patch.object(wire, "observe", side_effect=replies), \
                    patch("wire.time.monotonic", side_effect=times), patch("wire.time.sleep"), \
                    self.assertRaisesRegex(TimeoutError, f"config shard.*{bound} seconds"):
                wire.exchange(None, 1, step, {})
        with patch.object(wire, "observe", return_value={**cleanup, "pendingRangeDeletions": -1}), \
                patch("wire.time.sleep") as sleep, self.assertRaises(Violation):
            wire.exchange(None, 1, step, {})
        sleep.assert_not_called()

    def test_reopen_preserves_the_phase_without_repeating_bootstrap(self):
        for phase in ("draining", "only"):
            plan = model.program(phase)
            at, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
            data, config = plan.steps[at - 2:at]
            self.assertIs(type(data), owners.DataStep)
            self.assertTrue(config.on_member)
            self.assertEqual([s.command for s in (data, config)], ["fsync", "fsync"])
            resumed = plan.steps[at:at + 5]
            self.assertTrue(all(model.RESTART in s.rules for s in resumed))
            self.assertEqual(resumed[3].expect, model.listing(phase).expect)
            self.assertNotIn("addShard", [s.command for s in plan.steps])
            self.assertLess(at, next(i for i, s in enumerate(plan.steps)
                                     if s.command == "transitionFromDedicatedConfigServer"))
            self.assertEqual(at < next(i for i, s in enumerate(plan.steps) if s.command == "movePrimary"),
                             phase == "draining")

    def test_private_profiles_and_no_substitutions(self):
        groups = list(run.deployments(run.selected(model.SUITE, None)))
        self.assertEqual(len(groups), 4)
        for profile, (setup, plan) in groups:
            self.assertEqual((profile, setup), (replica.SHARDS, owners.bootstrap()))
            restore, = (i for i, s in enumerate(plan.steps) if s.command == "transitionFromDedicatedConfigServer")
            self.assertEqual(plan.steps[restore + 1].expect, model.listing("restore").expect)
            self.assertTrue(any(s.request.get("primaryShard") == routing.SHARD for s in plan.steps[restore:]))
            truncated = replace(plan, steps=plan.steps[:restore])
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([truncated], contract.rulebook())
