from contextlib import nullcontext
from dataclasses import replace
from pathlib import Path
import signal
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch

import contract
import matrix
import run
import targets
import wire
from mongo80 import owners, replica, routing, transfer_restart as model
from mongo80.terms import InterruptCommit, Long, OneOf, Unsupported, Violation, check


def observation(step, balance):
    return {"ok": 1, "recoveryToken": {}, "cursor": {
        "id": Long(0), "ns": step.request["$db"] + "." + step.request["find"],
        "firstBatch": [{"_id": 1, "balance": balance}]}}


class TransferRestartTests(unittest.TestCase):
    def test_private_schedules_flush_both_then_dispatch_without_a_response(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(len(plans), 7)
        groups = list(run.deployments(plans))
        self.assertEqual(groups, [(replica.SHARDS, [owners.bootstrap(), p]) for p in plans[1:]])
        for p in plans[1:]:
            self.assertNotIn(p, contract.compile_plans("fast"))
            cut, = [i for i, s in enumerate(p.steps) if type(s.expect) is InterruptCommit]
            data, config, dispatch, restart = p.steps[cut-2:cut+2]
            self.assertEqual([data.command, config.command], ["fsync"] * 2)
            self.assertIs(type(data), owners.DataStep)
            self.assertTrue(config.on_member)
            self.assertEqual(dispatch.command, "commitTransaction")
            self.assertEqual(dispatch.request["writeConcern"], {"w": "majority"})
            self.assertEqual(dispatch.request["recoveryToken"].name, "participantToken3")
            self.assertEqual(dispatch.flags, 0)
            self.assertNotIn("wire.silence", dispatch.rules)
            self.assertEqual(matrix.outcome(dispatch.expect), "interrupted")
            self.assertTrue(restart.reopen_before)
            self.assertEqual(restart.preserve, ("session1",))
            settled = [s for s in p.steps if model.SETTLED in s.rules]
            self.assertEqual(len(settled), 2)
            self.assertEqual(sum(s.on_member for s in settled), 1)
            self.assertEqual(sum(type(s) is owners.DataStep for s in settled), 1)
            for s in settled:
                check(s.expect, {"ok": 1, "transactions": {"currentPrepared": Long(0)}}, {})
                check(s.pending, {"ok": 1, "transactions": {"currentPrepared": Long(1)}}, {})
                with self.assertRaises(Violation):
                    check(s.pending, {"ok": 1, "transactions": {"currentPrepared": Long(2)}}, {})

    def test_pair_must_agree_and_both_balances_must_be_exact(self):
        for shard in (routing.SHARD, owners.SHARD):
            plan = model.interrupted(shard, 0)
            a, b, token, commit = [s for s in plan.steps if model.ATOMIC in s.rules]
            self.assertEqual(a.request["readConcern"], {"level": "snapshot"})
            self.assertTrue(a.request["startTransaction"])
            self.assertNotIn("startTransaction", b.request)
            self.assertEqual(a.request["lsid"]["id"].name, "session2")
            for s in (b, token, commit):
                self.assertEqual(s.request["lsid"], a.request["lsid"])
                self.assertEqual(s.request["txnNumber"], a.request["txnNumber"])
            self.assertEqual(commit.request["recoveryToken"].name, token.expect.fields["recoveryToken"].name)
            self.assertEqual(commit.request["writeConcern"], {"w": "majority"})
            for x, y in ((10, 10), (7, 13)):
                env = {}
                check(a.expect, observation(a, x), env)
                check(b.expect, observation(b, y), env)
                for bad in ({}, observation(b, 23 - y), observation(b, 16)):
                    with self.assertRaises(Violation):
                        check(b.expect, bad, env)
                for rows in ([], [{"_id": 1, "balance": x}] * 2):
                    bad = observation(a, x)
                    bad["cursor"]["firstBatch"] = rows
                    with self.assertRaises(Violation):
                        check(a.expect, bad, env)

    def test_dispatch_leaves_the_connection_open_until_the_interruption(self):
        plan = model.interrupted(routing.SHARD, 2)
        events = []
        deployment = Mock(profile=replica.SHARDS, port=30001, router_port=30002, data_port=30003)
        deployment.reopen.side_effect = lambda **opts: events.append(("interrupt", opts))
        counts = run.empty_counts()
        def observe(conn, number, step, env):
            self.assertIsNot(type(step.expect), InterruptCommit)
            if step.command == "startSession":
                env.setdefault("session1", "opaque")
            if type(step.expect) is OneOf:
                check(step.expect, observation(step, 10), env)
        with patch.object(wire, "connect", side_effect=nullcontext), \
                patch.object(wire, "exchange", side_effect=observe), \
                patch.object(wire, "dispatch", side_effect=lambda port, *_: events.append(("dispatch", port))), \
                patch.object(run.time, "sleep", side_effect=lambda s: events.append(("delay", s))):
            run.execute("durable", [plan], deployment, counts, None)
        self.assertFalse(counts["failures"])
        self.assertEqual(counts["passedSteps"], len(plan.steps))
        self.assertEqual(events, [("dispatch", 30002), ("delay", .002), ("interrupt", {"interrupting_commit": True})])
        self.assertEqual(counts["interruptedCommits"],
                         [{"history": plan.name, "delayMS": 2, "outcome": "unchanged"}])

    def test_no_router_drain_before_both_members_are_interrupted(self):
        deployment = targets.Deployment("mongodb", Path("mongod"), Path("private"), replica.SHARDS)
        deployment.endpoint = targets.Endpoint(Mock(), 30001, router_port=30002)
        deployment.shard = targets.Endpoint(Mock(), 30003)
        deployment.router_stack = Mock()
        events = []
        deployment.stack.callback(lambda: events.append("router"))
        for member in (deployment.endpoint, deployment.shard):
            member.proc.kill.side_effect = lambda port=member.port: events.append(port)
            member.proc.wait.side_effect = lambda timeout: events.append("wait") or -signal.SIGKILL
        with patch.object(deployment, "_start") as start:
            deployment.reopen(interrupting_commit=True)
        deployment.router_stack.close.assert_not_called()
        self.assertEqual(events, [30001, 30003, "wait", "wait", "router"])
        start.assert_called_once_with(30001)

    def test_router_cleanup_follows_verified_exit_of_owned_member(self):
        for killed, status in ((False, 0), (True, -signal.SIGKILL), (True, 0)):
            member = targets.Endpoint(Mock(), 30001)
            child = Mock()
            child.poll.return_value = None
            child.wait.return_value = status
            error = self.assertRaises(targets.StartupError) if killed and status == 0 else nullcontext()
            with TemporaryDirectory() as data, \
                    patch.object(targets.subprocess, "Popen", return_value=nullcontext(child)) as start, \
                    patch.object(targets, "wait_for_mongodb", return_value=30002), error:
                with targets.mongos("mongos", Path(data), member) as port:
                    self.assertIn(replica.SET_NAME + "/localhost:30001", start.call_args.args[0])
                    self.assertEqual(port, 30002)
                    member.interrupted = killed
            self.assertEqual(child.kill.call_count, int(killed))
            self.assertEqual(child.terminate.call_count, int(not killed))
            child.wait.assert_called_once_with(timeout=15)

    def test_reject_mutations_and_unrelated_processes(self):
        p = model.interrupted(owners.SHARD, 0)
        rules = contract.rulebook()
        for index, step in enumerate(p.steps):
            if type(step.expect) is InterruptCommit or step.command == "fsync":
                bad = replace(step, expect=InterruptCommit(10))
                with self.assertRaisesRegex(ValueError, "interrupted commit schedule"):
                    contract.validate([replace(p, steps=p.steps[:index] + (bad,) + p.steps[index+1:])], rules)
        for delay in (-1, 1, 30, False):
            with self.assertRaises(Unsupported):
                model.interrupted(owners.SHARD, delay)
        for target, profile in (("memory", replica.SHARDS), ("durable", "replica")):
            with self.assertRaises(ValueError):
                targets.Deployment(target, None, None, profile).reopen(interrupting_commit=True)
