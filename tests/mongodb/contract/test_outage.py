from contextlib import nullcontext
from dataclasses import replace
from pathlib import Path
import signal
import unittest
from unittest.mock import Mock, call, patch

import contract
from mongo80 import outage, owners, replica
from mongo80.terms import Long, Violation, check
import run
import targets
import wire


class OutageTests(unittest.TestCase):
    def test_complete_partial_and_rejected_reads_are_disjoint(self):
        h = outage.loss()
        first, second = [s for s in h.steps if "outage.required" in s.rules]
        self.assertEqual(first.request["filter"], {"_id": 0})
        self.assertEqual(second.request["filter"], {})
        partial = h.steps[-1]
        self.assertTrue(partial.request["allowPartialResults"])
        cursor = partial.expect.fields["cursor"].fields
        rows = cursor["firstBatch"]
        self.assertEqual([d["_id"] for d in rows], [-7, -1, 20, 21, 35])
        self.assertEqual(rows[2]["rank"], 14)
        reply = {"ok": 1.0, "cursor": cursor}
        check(partial.expect, reply, {})
        for bad in ({"partialResultsReturned": False}, {"id": Long(3)},
                    {"firstBatch": rows[:-1]}, {"firstBatch": rows + [{"_id": 0}]}):
            with self.assertRaises(Violation):
                check(partial.expect, {"ok": 1.0, "cursor": {**cursor, **bad}}, {})
        with self.assertRaises(Violation):
            check(partial.expect, {"ok": 1.0, "cursor": {k: v for k, v in cursor.items()
                                                        if k != "partialResultsReturned"}}, {})
        for step in (first, second):
            with self.assertRaises(Violation):
                check(step.expect, reply, {})
            with self.assertRaises(Violation):
                check(step.expect, {**reply, "ok": 0.0}, {})

    def test_persistent_rejoin_preserves_both_the_binding_and_the_local_write(self):
        h = outage.loss(restore=True)
        i, = [i for i, s in enumerate(h.steps) if type(s) is outage.RestoreData]
        j, = [i for i, s in enumerate(h.steps) if type(s) is outage.StopData]
        self.assertIsInstance(h.steps[j-1], owners.DataStep)
        self.assertEqual(h.steps[j-1].command, "fsync")
        self.assertEqual(h.steps[i].command, "hello")
        self.assertFalse(any(type(s) is owners.DataStep for s in h.steps[j:i]))
        full = h.steps[i+2].expect.fields["cursor"].fields
        self.assertEqual([d["_id"] for d in full["firstBatch"]], [-7, -1, 0, 1, 4, 10, 11, 19, 20, 21, 35])
        self.assertEqual(full["firstBatch"][8]["rank"], 14)
        self.assertFalse(full["partialResultsReturned"].pattern)
        self.assertEqual(h.steps[i+3].expect.fields["cursor"].fields["firstBatch"][0]["uuid"].name,
                         "partitionId")
        for k in (i, j, j-1):
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([replace(h, steps=h.steps[:k] + h.steps[k+1:])], contract.rulebook())

    def test_runner_isolates_controlled_loss_and_routes_the_recovery_hello(self):
        groups = list(run.deployments(run.selected("partition-loss", None)))
        self.assertEqual(len(groups), 2)
        for profile, (bootstrap, h) in groups:
            self.assertEqual((profile, bootstrap), (replica.SHARDS, owners.bootstrap()))
            deployment = Mock(profile=replica.SHARDS, port=22051, router_port=22052, data_port=22053)
            report = run.empty_counts()
            with patch.object(wire, "connect", side_effect=nullcontext), patch.object(wire, "exchange") as exchange:
                run.execute("durable", [h], deployment, report, None)
            self.assertEqual(report["passedHistories"], 1)
            recovering = h == outage.loss(restore=True)
            events = [call(restore=False)] + ([call(restore=True)] if recovering else [])
            self.assertEqual(deployment.transition_data.call_args_list, events)
            deployment.reopen.assert_not_called()
            for step, exchange_call in zip(h.steps, exchange.call_args_list, strict=True):
                port = 22053 if isinstance(step, owners.DataStep) else 22051 if step.on_member else 22052
                self.assertEqual(exchange_call.args[0], port)

    def test_only_interrupt_the_owned_shard_once_and_reuse_its_port(self):
        deployment = targets.Deployment("durable", Path("member"), Path("stores"), replica.SHARDS)
        deployment.endpoint = targets.Endpoint(Mock(), 22051, router_port=22052)
        deployment.shard = targets.Endpoint(Mock(), 22053)
        deployment.shard_stack = deployment.stack.enter_context(targets.ExitStack())
        proc = deployment.shard.proc
        proc.poll.side_effect = (None, -signal.SIGKILL)
        proc.wait.return_value = -signal.SIGKILL
        with self.assertRaises(ValueError):
            deployment.transition_data(restore=True)
        deployment.transition_data(restore=False)
        with self.assertRaises(ValueError):
            deployment.transition_data(restore=False)
        proc.kill.assert_called_once_with()
        replacement = targets.Endpoint(Mock(), 22053)
        with patch.object(targets, "server", return_value=nullcontext(replacement)) as server:
            deployment.transition_data(restore=True)
        server.assert_called_once_with("durable", Path("member"), Path("stores/shard"), replica.SHARDS,
                                       22053, peer_port=22051, data_member=True)
        self.assertIs(deployment.shard, replacement)
        deployment.endpoint.proc.kill.assert_not_called()
        self.assertEqual(deployment.router_port, 22052)
        deployment.stack.close()
