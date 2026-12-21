from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import collection_move as move, owners, replica
from mongo80.terms import Long, Millis, Violation, check
import run
import wire


class CollectionMoveTests(unittest.TestCase):
    def test_only_completed_moves_can_change_the_owner_and_require_five_minutes(self):
        for cancel in (True, False):
            plan = move.move(cancel=cancel)
            self.assertEqual(contract.long_replacement(plan), not cancel)
            self.assertEqual(plan in contract.compile_plans("fast"), cancel)
            commands = [s.command for s in plan.steps]
            trigger = commands.index("moveCollection")
            launch = trigger - plan.steps[trigger].start_before
            self.assertEqual(plan.steps[launch].rules[-1], "transfer.active")
            self.assertEqual(commands[launch:trigger], ["aggregate", "insert", "update", "delete"]
                             + (["abortMoveCollection"] if cancel else []))
            rows = [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps if "transfer.owner" in s.rules]
            changed = "config" if cancel else owners.SHARD
            self.assertEqual(rows, [[{"shard": s}] for s in ("config", "config", changed, changed, "config")])
            clocks = [s for s in plan.steps if "transfer.clock" in s.rules]
            if cancel:
                self.assertFalse(clocks)
                with self.assertRaises(Violation):
                    check(plan.steps[trigger].expect, {"ok": 1}, {})
            else:
                env = {}
                base = {"ok": 1, "msg": "isdbgrid", "localTime": Millis(100)}
                check(clocks[0].expect, base, env)
                with self.assertRaises(Violation):
                    check(clocks[1].expect, {**base, "localTime": Millis(300099)}, env)
                check(clocks[1].expect, {**base, "localTime": Millis(300100)}, env)

    def test_observe_one_private_namespace_and_reject_early_reply_or_closed_socket(self):
        ns = "route_move_cancel.items"
        step = move.active(ns)
        row = {"active": True, "type": "op", "op": "command", "secs_running": Long(2),
               "command": {"moveCollection": ns, "$db": "admin"}}

        def reply(rows):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate", "firstBatch": rows}}

        check(step.pending, reply([]), {})
        check(step.expect, reply([row]), {})
        for rows in ([row, row], [{**row, "command": {"moveCollection": "other", "$db": "admin"}}],
                     [{**row, "secs_running": 0}], [{**row, "active": False}]):
            with self.assertRaises(Violation):
                check(step.expect, reply(rows), {})
        with (patch("wire.select.select", side_effect=[([], [], []), ([object()], [], [])]),
              patch("wire.observe", return_value=reply([])) as observe, patch("wire.time.sleep")):
            with self.assertRaisesRegex(Violation, "replied or closed"):
                wire.exchange(None, 4, step, {}, moving=object())
            observe.assert_called_once()

    def test_live_changes_require_correct_placement_and_all_effects_after_the_decision(self):
        for cancel in (False, True):
            plan = move.move(cancel=cancel)
            reads = [s for s in plan.steps if not s.on_member and type(s) is not owners.DataStep
                     and s.request.get("find") == "items" and "batchSize" not in s.request]
            self.assertEqual(len(reads), 3)
            first, later, last = [s.expect.fields["cursor"].fields["firstBatch"] for s in reads]
            self.assertEqual([r["_id"] for r in first], list(range(1, 8)))
            self.assertEqual([r["_id"] for r in later], [1, 2, 3, 4, 6, 7, 8])
            self.assertEqual((later[0]["v"], later[-1]["v"], last[-1]["v"]), (11, 80, 82))
            self.assertEqual(last[-1]["label"], "live")
            for index, step in enumerate(plan.steps):
                if step.command in ("moveCollection", "abortMoveCollection"):
                    bad = replace(step, request={**step.request, step.command: "other.collection"})
                    steps = (*plan.steps[:index], bad, *plan.steps[index+1:])
                    with self.assertRaisesRegex(ValueError, "two-shard"):
                        contract.validate([replace(plan, steps=steps)], contract.rulebook())

    def test_isolate_each_move_with_its_own_members(self):
        groups = list(run.deployments(run.selected("collection-move", None)))
        self.assertEqual(len(groups), 2)
        for profile, (bootstrap, plan) in groups:
            self.assertEqual((profile, bootstrap), (replica.SHARDS, owners.bootstrap()))
            self.assertIn(plan, (move.move(), move.move(cancel=True)))
