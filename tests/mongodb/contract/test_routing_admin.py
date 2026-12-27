from dataclasses import replace
import unittest

import contract
from mongo80 import replica, routing_admin as ops
from mongo80.terms import Violation, check, resolve
import run


class RouterMaintenanceTests(unittest.TestCase):
    def test_global_cache_and_placement_cases_have_separate_deployments(self):
        plans = run.selected("routing-admin", None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), len(plans) - 1)
        for profile, (setup, case) in groups:
            self.assertEqual((profile, setup.name), (replica.ROUTER, replica.ROUTER_INIT))
            self.assertEqual(setup, plans[0])
            self.assertIn(case, plans[1:])

    def test_repeated_refresh_is_followed_by_new_data_and_complete_sorted_reads(self):
        for member in (True, False):
            plan = ops.refresh("member" if member else "router", member)
            flushes = [s for s in plan.steps if s.command == "flushRouterConfig"]
            namespace, database, whole = [s.request[s.command] for s in flushes]
            self.assertEqual(namespace, database + ".items")
            self.assertEqual(whole, 1)
            for previous, flush in enumerate(flushes, 2):
                self.assertEqual(flush.on_member, member)
                index = plan.steps.index(flush)
                insert, query = plan.steps[index + 1:index + 3]
                self.assertEqual((insert.command, query.command), ("insert", "find"))
                self.assertFalse(insert.on_member or query.on_member)
                batch = query.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(len(batch), previous + 1)
                self.assertEqual(batch[-1], insert.request["documents"][0])

    def test_refresh_events_preserve_the_selected_scope(self):
        plan, = ops.clients()
        commands = [s for s in plan.steps if s.command == "flushRouterConfig"]
        self.assertEqual(len(commands), 3)
        for slot, step in enumerate(commands):
            event, = step.expect.fields["events"]
            self.assertEqual(event["database"], "admin")
            check(event["command"], step.request["command"], {})
            with self.assertRaises(Violation):
                check(event["command"], commands[slot - 1].request["command"], {})

    def test_cleanup_is_scoped_to_the_only_primary(self):
        history = ops.cleanup()
        direct, obsolete, via = (s for s in history.steps if s.command == "cleanupOrphaned")
        for step in (direct, obsolete):
            self.assertTrue(step.on_member)
            check(step.expect, {"ok": 1}, {})
        self.assertEqual(obsolete.request["startingFromKey"], {"code": 7})
        self.assertFalse(via.on_member)
        with self.assertRaises(Violation):
            check(via.expect, {"ok": 1}, {})
        forged = replace(history, steps=tuple(replace(s, on_member=True) if s is via else s
                                               for s in history.steps))
        with self.assertRaisesRegex(ValueError, "invalid config member"):
            contract.validate([forged], contract.rulebook())

    def test_explicit_registration_cannot_be_redirected(self):
        plan = ops.registration()
        scoped, malformed = (s for s in plan.steps if s.command == "addShard")
        local = "specRS/localhost:22001"
        self.assertEqual(resolve(scoped.request, {"configConnection": local})["addShard"], local)
        self.assertEqual(malformed.invalid_type, "addShard")
        for change in ({"addShard": "other/localhost:22002"}, {"$db": "admin"}):
            altered = replace(scoped, request={**scoped.request, **change})
            with self.assertRaisesRegex(ValueError, "private cluster maintenance"):
                contract.validate([replace(plan, steps=tuple(altered if s is scoped else s for s in plan.steps))],
                                  contract.rulebook())

    def test_only_admin_cleanup_succeeds_for_an_unsharded_namespace(self):
        plan = ops.cleanup_ordinary()
        self.assertNotIn("shardCollection", [s.command for s in plan.steps])
        wrong, accepted = (s for s in plan.steps if s.command == "cleanupOrphaned")
        self.assertTrue(wrong.on_member and accepted.on_member)
        self.assertEqual({**wrong.request, "$db": "admin"}, accepted.request)
        with self.assertRaises(Violation):
            check(wrong.expect, {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(accepted.expect, {"ok": 0}, {})
        self.assertEqual(len(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]), 2)

    def test_successful_drain_requires_another_recipient(self):
        history = ops.dedicated()
        _, drain = (s for s in history.steps if s.command == "transitionToDedicatedConfigServer")
        for reply in ({"ok": 0}, {"ok": 1, "state": "started"}, {"ok": 1, "state": "ongoing"}):
            check(drain.expect, reply, {})
        for reply in ({"ok": 1}, {"ok": 1, "state": "completed"}, {"state": "started"}):
            with self.assertRaises(Violation):
                check(drain.expect, reply, {})
        self.assertEqual(history.steps[-3].command, "listShards")
        self.assertEqual(history.steps[-1].command, "find")

    def test_rejected_migrations_preserve_the_interval_and_every_owner(self):
        for plan in (ops.chunks(), ops.ranges()):
            for step in plan.steps:
                if step.command in ("moveRange", "moveChunk"):
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1}, {})
            self.assertEqual([s.command for s in plan.steps[-5:]],
                             ["mergeChunks", "split", "balancerStart", "aggregate", "find"])
            self.assertEqual(plan.steps[-5].request["bounds"], ops.bounds(0, 20))
            self.assertEqual(plan.steps[-4].request["middle"], ops.point(10))
            self.assertEqual([s.expect for s in plan.steps if s.command == "aggregate"],
                             [plan.steps[-2].expect] * 2)
            self.assertEqual([d["code"] for d in plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]],
                             [0, 4, 10, 15, 20])
