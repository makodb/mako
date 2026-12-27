from contextlib import ExitStack, contextmanager, nullcontext
from dataclasses import replace
from pathlib import Path
import signal
import unittest
from unittest.mock import Mock, patch

import contract
import run
import targets
from mongo80 import owners, replica, routing, transfer_restart as model
from mongo80.terms import InterruptCommit, Long, ObjectId, Unsupported, Violation, check


def greeting(pid, counter=Long(3)):
    return {"ok": 1.0, "isWritablePrimary": True, "topologyVersion": {"processId": pid, "counter": counter}}


def deployment(target="durable"):
    pair = targets.Deployment(target, Path("ordinary"), Path("private"), replica.SHARDS)
    pair.endpoint = targets.Endpoint(Mock(), 30001, router_port=30002)
    pair.shard = targets.Endpoint(Mock(), 30003)
    pair.shard_stack = pair.stack.enter_context(ExitStack())
    for p in (pair.endpoint, pair.shard):
        p.proc.poll.return_value = None
        def wait(timeout, proc=p.proc):
            proc.poll.return_value = -signal.SIGKILL
            return proc.poll.return_value
        p.proc.wait.side_effect = wait
    pair.router_stack = Mock()
    return pair


class OneMemberRestart(unittest.TestCase):
    def test_isolated_deployments_preserve_one_voter_and_all_public_outcomes(self):
        plans = contract.compile_plans(model.SINGLE)
        self.assertEqual(len(plans), 13)
        self.assertEqual(list(run.deployments(plans)), [(replica.SHARDS, [owners.bootstrap(), p]) for p in plans[1:]])
        for plan in plans[1:]:
            self.assertNotIn(plan, contract.compile_plans("fast"))
            cut, = [i for i, s in enumerate(plan.steps) if type(s.expect) is InterruptCommit]
            before = plan.steps[cut-4:cut-2]
            self.assertEqual(tuple(s.rules[-1] for s in before), (model.IDENTITY,) * 2)
            self.assertTrue(before[0].on_member)
            self.assertIs(type(before[1]), owners.DataStep)
            self.assertEqual([s.command for s in plan.steps[cut-2:cut]], ["fsync"] * 2)
            dispatch, restore = plan.steps[cut:cut+2]
            self.assertIn(dispatch.expect.member, model.MEMBERS)
            self.assertIn(model.DISPATCH_ONE, dispatch.rules)
            self.assertTrue(restore.reopen_before)
            self.assertEqual(restore.preserve, ("session1", "configProcess", "dataProcess"))
            self.assertEqual(sum(model.SETTLED_ONE in s.rules for s in plan.steps), 2)
            self.assertEqual(sum(model.ATOMIC in s.rules for s in plan.steps), 4)
            for step in plan.steps:
                self.assertFalse({"owners.restart", model.DISPATCH, model.SETTLED}.intersection(step.rules))

    def test_only_the_interrupted_member_gets_a_new_process_id(self):
        ids = {role: ObjectId(bytes([i]) * 12) for i, role in enumerate(model.MEMBERS)}
        env = {}
        for role, pid in ids.items():
            check(model.identity(role).expect, greeting(pid), env)
        replacement = ObjectId(bytes([2]) * 12)
        for interrupted in model.MEMBERS:
            current = env.copy()
            for role, original in ids.items():
                expected = model.identity(role, restarted=interrupted).expect
                good = replacement if role == interrupted else original
                for bad in ({*ids.values(), replacement, bytes(12)} - {good}):
                    with self.assertRaises(Violation):
                        check(expected, greeting(bad), current.copy())
                for counter in (Long(-1), 3):
                    with self.assertRaises(Violation):
                        check(expected, greeting(good, counter), current.copy())
                check(expected, greeting(good, Long(6)), current)

    def test_only_selected_owned_process_gets_a_signal(self):
        for target in ("durable", "mongodb"):
            for role in model.MEMBERS:
                pair = deployment(target)
                data = role == "data"
                killed, survivor = (pair.shard, pair.endpoint) if data else (pair.endpoint, pair.shard)
                replacement = targets.Endpoint(Mock(), killed.port)
                with pair.stack, patch.object(targets, "server", return_value=nullcontext(replacement)) as start:
                    pair.reopen_member(role)
                    self.assertIs(pair.shard if data else pair.endpoint, replacement)
                    self.assertIs(pair.endpoint if data else pair.shard, survivor)
                    killed.proc.kill.assert_called_once_with()
                    killed.proc.wait.assert_called_once_with(timeout=15)
                    self.assertTrue(killed.interrupted)
                    survivor.proc.kill.assert_not_called()
                    self.assertFalse(survivor.interrupted)
                    self.assertEqual(pair.router_stack.close.call_count, int(not data and target == "mongodb"))
                    self.assertEqual(start.call_args.args,
                                     (target, pair.binary, pair.data / ("shard" if data else "config"),
                                      replica.SHARDS, killed.port))
                    self.assertEqual(start.call_args.kwargs.get("data_member", False), data)
                    self.assertEqual(start.call_args.kwargs["peer_port"], survivor.port)

    def test_mongos_drains_with_the_replacement_data_member_still_available(self):
        events = []
        pair = deployment("mongodb")
        pair.router_stack = pair.stack.enter_context(ExitStack())
        pair.router_stack.callback(events.append, "router")

        @contextmanager
        def replacement(*args, **kwargs):
            try:
                yield targets.Endpoint(Mock(), 30003)
            finally:
                events.append("data")

        with pair.stack, patch.object(targets, "server", replacement):
            pair.reopen_member("data")
            self.assertEqual(events, [])
        self.assertEqual(events, ["router", "data"])

    def test_fail_closed_before_kill_and_before_continuing(self):
        for which in ("other", "both", None):
            pair = deployment()
            with self.assertRaises(ValueError):
                pair.reopen_member(which)
            pair.shard.proc.kill.assert_not_called()
            pair.endpoint.proc.kill.assert_not_called()
        for role in model.MEMBERS:
            with self.assertRaises(ValueError):
                deployment("memory").reopen_member(role)
            pair = deployment()
            pair.shard.proc.poll.return_value = 0
            with self.assertRaises(targets.StartupError):
                pair.reopen_member(role)
            pair.endpoint.proc.kill.assert_not_called()
            pair = deployment()
            with pair.stack, patch.object(targets, "server", return_value=nullcontext(targets.Endpoint(Mock(), 30005))):
                with self.assertRaisesRegex(targets.StartupError, "changed address"):
                    pair.reopen_member(role)

    def test_dispatch_and_identity_are_bound_to_a_single_schedule(self):
        with self.assertRaises(Unsupported):
            model.interrupted(owners.SHARD, 0, "unknown")
        plan = model.interrupted(routing.SHARD, 0, "data")
        rules = contract.rulebook()
        for i, step in enumerate(plan.steps):
            if type(step.expect) is InterruptCommit:
                bad = replace(step, expect=replace(step.expect, member="config"))
            elif model.IDENTITY in step.rules:
                bad = replace(step, on_member=not step.on_member)
            else:
                continue
            with self.assertRaisesRegex(ValueError, "interrupted commit schedule"):
                contract.validate([replace(plan, steps=plan.steps[:i] + (bad,) + plan.steps[i+1:])], rules)
