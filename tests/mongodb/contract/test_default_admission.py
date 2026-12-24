"""Endpoint and input distinctions for the default-concern commands."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import default_admission as admission
from mongo80 import owners, replica, routed_txn, stable_client
from mongo80.terms import Millis, Timestamp, Violation, check


def reject(code):
    return {"ok": 0, "code": code, "errmsg": "rejected"}


def revision(i, cached):
    value = {
        "ok": 1, "defaultReadConcernSource": "global", "defaultWriteConcernSource": "global",
        "defaultReadConcern": {"level": "majority" if i == 1 else "local"},
        "defaultWriteConcern": {"w": 1 if i == 1 else "majority", "wtimeout": 5000},
        "updateOpTime": Timestamp(100 + i), "updateWallClockTime": Millis(200 + i),
        "localUpdateWallClockTime": Millis(300 + i)}
    if cached:
        value["inMemory"] = True
    return value


class Admission(unittest.TestCase):
    def test_the_two_endpoint_errors_cannot_substitute_for_each_other(self):
        direct = admission.standalone().steps
        shard = [s for s in admission.shards().steps if type(s) is owners.DataStep]
        for steps, code in ((direct, 51300), (shard, 51301)):
            self.assertEqual([s.command for s in steps], [admission.GET, admission.SET])
            for step in steps:
                self.assertFalse(step.on_member)
                check(step.expect, reject(code), {})
                for wrong in (reject(code ^ 1), reject(10107), {"ok": 0}, {"ok": 1}):
                    with self.assertRaises(Violation):
                        check(step.expect, wrong, {})

    def test_rejections_are_followed_by_two_lookups_of_the_original_revision(self):
        first, *steps = admission.invalid().steps
        env = {}
        check(first.expect, {**revision(1, False), "defaultWriteConcern": {"w": 1, "wtimeout": 500}}, env)
        expected = [14, 14, 14, 2, 2, 20, 9, 2, 2, 2, 2, 2]
        self.assertEqual(len(steps), 3 * len(expected))
        for i, code in enumerate(expected):
            failed, cache, disk = steps[3 * i:3 * i + 3]
            check(failed.expect, reject(code), {})
            if code == 9:
                check(failed.expect, reject(2), {})
            with self.assertRaises(Violation):
                check(failed.expect, reject(13), {})
            for cached, view in ((True, cache), (False, disk)):
                reply = {**revision(1, cached), "defaultWriteConcern": {"w": 1, "wtimeout": 500}}
                check(view.expect, reply, env)
                with self.assertRaises(Violation):
                    check(view.expect, {**reply, "updateOpTime": Timestamp(500)}, env)

    def test_client_preserves_false_status_reply_and_message(self):
        standalone, member = stable_client.ordinary(admission.clients())
        for plan, index, code in ((standalone, 0, 51300), (member, 1, 14)):
            call = plan.steps[index]
            sent = dict(call.request["command"])
            if plan.profile == "replica":
                sent["$readPreference"] = {"mode": "primaryPreferred"}
            event = {"name": call.command, "database": "admin", "command": sent}
            result = {"events": [event], "success": False, "reply": reject(code), "error": "bad input"}
            check(call.expect, result, {})
            for edit in ({"success": True}, {"error": ""}, {"reply": reject(13)}, {"events": []},
                         {"events": [{**event, "command": {**sent, "readConcern": {"level": "local"}}}]}):
                with self.assertRaises(Violation):
                    check(call.expect, {**result, **edit}, {})

    def test_cache_first_on_the_other_router_and_exact_revision_on_config(self):
        plan = admission.refresh()
        env, current, first, channels = {}, 0, [], []
        for s in plan.steps:
            second = type(s) is routed_txn.SecondRouter
            if s.command == admission.SET:
                current += 1
                self.assertEqual(second, current == 2)
                check(s.expect, revision(current, False), env)
                continue
            cached = s.request["inMemory"]
            check(s.expect, revision(current, cached), env)
            if s.on_member:
                self.assertFalse(second)
                self.assertIsNone(s.pending)
                first.append((current, cached))
            if admission.WAIT in s.rules:
                channels.append((current, second, cached))
                if current == 2:
                    check(s.pending, revision(1, cached), env)
                    with self.assertRaises(Violation):
                        check(s.pending, {**revision(1, cached), "updateOpTime": Timestamp(102)}, env)
            else:
                self.assertIsNone(s.pending)
        self.assertEqual(first, [(n, mem) for n in (1, 2) for mem in (True, False)])
        self.assertEqual(channels, [(n, second, mem) for n in (1, 2)
                                    for second in (n == 1, n == 2) for mem in (True, False)])

    def test_profile_setup_isolated_and_exact(self):
        pair = admission.refresh()
        shard = admission.shards()
        groups = list(run.deployments(run.selected(admission.SUITE, None)))
        self.assertIn((replica.ROUTERS, [routed_txn.bootstrap(), pair]), groups)
        self.assertIn((replica.SHARDS, [owners.bootstrap(), shard]), groups)
        for plan in (pair, shard):
            with self.assertRaises(ValueError):
                contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook())
        self.assertNotIn(pair.name, {h.name for h in contract.compile_plans("fast")})
