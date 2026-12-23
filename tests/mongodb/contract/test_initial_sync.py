from dataclasses import replace
import unittest
from unittest.mock import MagicMock, patch

import contract
from mongo80 import initial_sync as sync, replica, voters
from mongo80.terms import Long, Violation, check, resolve
import run
import voter_target


class InitialSyncTests(unittest.TestCase):
    def test_independent_group_rejects_mixed_or_mutated_controls(self):
        plan, = group = run.selected(sync.SUITE, None)
        self.assertEqual(plan, sync.history())
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertTrue(voter_target.sync_selection(group))
        with self.assertRaises(ValueError):
            voter_target.sync_selection([voters.bootstrap(), plan])
        self.assertRaises(ValueError, voter_target.deployment, "memory", None, None, group)
        self.assertRaises(ValueError, voter_target.deployment, "durable", None, None, group)
        i = next(i for i, s in enumerate(plan.steps) if s.command == "replSetReconfig")
        grow = plan.steps[i]
        for changed in (replace(grow, via="right"), replace(grow, before=grow.before[:1]),
                        replace(grow, before=(replace(grow.before[0], via="primary"), *grow.before[1:]))):
            forged = replace(plan, steps=(*plan.steps[:i], changed, *plan.steps[i + 1:]))
            with self.assertRaises(ValueError):
                voter_target.sync_selection([forged])
            with self.assertRaises(ValueError):
                contract.validate([forged], contract.rulebook())

    def test_reconfigure_adds_a_nonvoting_recipient_and_uses_the_next_version(self):
        steps = sync.history().steps
        env = voters.bindings(["p", "s", "n"])
        first = resolve(steps[0].request, env)["replSetInitiate"]
        grow = next(s for s in steps if s.command == "replSetReconfig")
        extended = resolve(grow.request, {**env, "initialVersion": 23})["replSetReconfig"]
        self.assertEqual(extended["version"], 24)
        self.assertEqual(extended["members"][:2], first["members"])
        self.assertEqual(extended["members"][2], {"_id": 2, "host": "n", "priority": 0, "votes": 0})
        self.assertEqual(resolve(grow.before[1].request, env)["data"], {"hostAndPort": "p"})
        redirect = next(s for s in steps if s.command == "replSetSyncFrom")
        self.assertEqual(resolve(redirect.request, env)["replSetSyncFrom"], "s")
        other = replace(redirect, request={**redirect.request, "replSetSyncFrom": sync.PRIMARY})
        altered = replace(sync.history(), steps=tuple(other if s is redirect else s for s in steps))
        with self.assertRaises(ValueError):
            contract.validate([altered], contract.rulebook())

    def test_initial_discovery_cannot_assign_an_existing_replica_as_recipient(self):
        group = voter_target.InitialSyncGroup("mongodb", None, None)
        self.assertEqual(group.controlled_members, (2,))
        idle = {"ok": 1, "isWritablePrimary": False}
        p = {"ok": 1, "isWritablePrimary": True, "primary": "p"}
        s = {**idle, "secondary": True, "primary": "p"}
        self.assertIsNone(group.assignment([idle, s, idle]))
        self.assertEqual(group.assignment([p, s, idle]), {"primary": 0, "left": 1, "right": 2})
        for moved in (p, s, {**idle, "setName": replica.SET_NAME}):
            with self.assertRaises(Violation):
                group.assignment([p, s, moved])
        group.roles = group.assignment([p, s, idle])
        step = next(s for s in sync.history().steps if s.command == "replSetReconfig")
        connection = MagicMock()
        with patch("wire.connect", return_value=connection) as connect, \
                patch("wire.observe", return_value={"ok": 1}) as read:
            group.transition(step)
            self.assertEqual([args.args[0] for args in connect.call_args_list], [group.ports[2]] * 2)
            self.assertEqual(resolve(read.call_args.args[2].request, read.call_args.args[3])["data"],
                             {"hostAndPort": group.addresses[0]})
            with self.assertRaises(ValueError):
                group.transition(replace(step, before=step.before[::-1]))

    def test_status_toggle_and_suppression_after_secondary(self):
        normal, disabled, wrong, enabled, _, _, final = [s for s in sync.history().steps
                                                        if s.command == "replSetGetStatus"]
        env = voters.bindings(["p", "s", "n"])
        base = {"ok": 1, "set": replica.SET_NAME, "myState": 5, "syncSourceHost": "p"}
        value = {**base, "initialSyncStatus": {"failedInitialSyncAttempts": 0, "initialSyncAttempts": []}}
        for step in (normal, enabled):
            check(step.expect, value, env)
            with self.assertRaises(Violation):
                check(step.expect, base, env)
        check(disabled.expect, base, env)
        check(wrong.expect, {"ok": 0, "code": 14, "errmsg": "wrong type"}, env)
        check(final.expect, {**base, "myState": 2}, env)
        for step, state in ((disabled, 5), (final, 2)):
            with self.assertRaises(Violation):
                check(step.expect, {**value, "myState": state}, env)

    def test_attempts_bind_source_order_status_counts_and_bson_widths(self):
        env = voters.bindings(["p", "s", "n"])
        error = {"syncSource": "p", "durationMillis": 11, "status": "canceled", "rollBackId": 1,
                 "operationsRetried": 0, "totalTimeUnreachableMillis": 0}
        success = {**error, "syncSource": "s", "status": "OK"}

        def verify(attempts, failed=1, *, saved=None):
            detail = {"failedInitialSyncAttempts": failed, "maxFailedInitialSyncAttempts": 10,
                      "initialSyncAttempts": attempts}
            response = {"ok": 1, "set": replica.SET_NAME, "myState": 5, "syncSourceHost": "s",
                        "initialSyncStatus": detail}
            bindings = env.copy() if saved is None else saved.copy()
            check(sync.retried(repeat=saved is not None), response, bindings)
            return bindings

        verify([error, success])
        retried = {**success, "durationMillis": 2999, "operationsRetried": 2, "totalTimeUnreachableMillis": 2000}
        saved = verify([error, retried])
        verify([error, retried], saved=saved)
        for change in ({"operationsRetried": 3}, {"durationMillis": 3000}, {"totalTimeUnreachableMillis": 1},
                       {"rollBackId": 2}):
            with self.assertRaises(Violation):
                verify([error, {**retried, **change}], saved=saved)
        for attempts in ([success, error], [error], [], [error, success, success]):
            with self.assertRaises(Violation):
                verify(attempts)
        with self.assertRaises(Violation):
            verify([error, success], 0)
        for changed in ({"status": "OK"}, {"durationMillis": Long(11)}, {"durationMillis": -1},
                        {"rollBackId": 0}, {"syncSource": "s"}, {"operationsRetried": -1},
                        {"totalTimeUnreachableMillis": True}):
            with self.assertRaises(Violation):
                verify([{**error, **changed}, success])
        for key in success:
            with self.assertRaises(Violation):
                verify([error, {k: v for k, v in success.items() if k != key}])
