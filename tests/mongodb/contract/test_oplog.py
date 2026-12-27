from dataclasses import replace
from contextlib import nullcontext
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

import contract
from mongo80 import oplog, replica
from mongo80.terms import Long, Millis, Timestamp, Violation, check
import run
import targets


class OplogTests(unittest.TestCase):
    def test_every_oplog_writer_gets_a_new_member(self):
        plans = run.selected("oplog", None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 11)
        for profile, group in groups:
            self.assertEqual(profile, "replica")
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0], replica.bootstrap())
            self.assertTrue(any(s.command in replica.PRIVATE_COMMANDS for s in group[1].steps))

    def test_orderly_shutdown_needs_a_normal_exit_and_the_original_address(self):
        for plan, startup in zip(oplog.orderly(), (64, None, 1024), strict=True):
            wait, mib, raw = plan.steps[-3:]
            self.assertEqual((wait.shutdown_signal, wait.exit_code, wait.startup_mb), ("SIGTERM", 0, startup))
            self.assertEqual(mib.expect, oplog.size_reply(1024, oplog.MIB))
            self.assertEqual(raw.expect, oplog.size_reply(1024, 1))
            with self.assertRaises(Violation):
                check(mib.expect, {"ok": 1, "ns": "local.oplog.rs", "capped": True, "maxSize": 64}, {})
            deployment = targets.Deployment("mongodb", Path("mongod"), Path("private"), "replica")
            proc = Mock()
            proc.poll.return_value = None
            deployment.endpoint = targets.Endpoint(proc, 22345)
            with patch.object(targets, "server", return_value=nullcontext(targets.Endpoint(Mock(), 22345))) as start:
                for change in (dict(startup_mb=123), dict(exit_code=False), dict(shutdown_signal="SIGKILL"),
                               dict(startup_mb=float(startup or 64))):
                    with self.assertRaises(ValueError):
                        deployment.reopen_oplog(plan, replace(wait, **change))
                proc.terminate.assert_not_called()
                proc.wait.return_value = -15
                with self.assertRaises(targets.StartupError):
                    deployment.reopen_oplog(plan, wait)
                start.assert_not_called()
                proc.wait.return_value = 0
                deployment.reopen_oplog(plan, wait)
                self.assertEqual(start.call_args.args[-1], 22345)
                self.assertEqual(start.call_args.kwargs, {"oplog_mb": startup})
                deployment.stack.close()

    def test_size_minimum_requires_consecutive_consistent_outcomes(self):
        before, change, observe, smaller, after = oplog.boundary().steps
        reply = {"ok": 1, "ns": "local.oplog.rs", "capped": True}
        retained = {**reply, "maxSize": replica.OPLOG_MB}
        accepted = {**reply, "maxSize": Long(990)}
        check(before.expect, retained, {})
        check(change.expect, {"ok": 1}, {})
        check(smaller.expect, {"ok": 0, "code": 2, "errmsg": "too small"}, {})
        for step in (observe, after):
            check(step.expect, accepted, {})
            with self.assertRaises(Violation):
                check(step.expect, retained, {})
        with self.assertRaises(Violation):
            check(change.expect, {"ok": 0, "code": 2, "errmsg": "too small"}, {})
        self.assertEqual(oplog.resize(size=990.0).request, change.request)

    def test_restart_is_tied_to_this_exact_resize_without_preserved_handles(self):
        history = oplog.recovery()
        flushed = oplog.recovery(flush=True)
        self.assertEqual(flushed.steps[2].command, "fsync")
        self.assertEqual(flushed.steps[:2] + flushed.steps[3:], history.steps)
        wait = history.steps[-2]
        self.assertTrue(wait.reopen_before)
        self.assertEqual(wait.preserve, ())
        self.assertEqual(wait.command, "hello")
        for bad in (replace(wait, preserve=("member",)), replace(wait, request={"ping": 1, "$db": "admin"})):
            malformed = replace(history, steps=(*history.steps[:-2], bad, history.steps[-1]))
            with self.assertRaisesRegex(ValueError, "replica recovery"):
                contract.validate([malformed], contract.rulebook())
        for bad in (0, 1000, 1024 * oplog.MIB):
            with self.assertRaises(Violation):
                check(history.steps[-1].expect,
                      {"ok": 1, "ns": "local.oplog.rs", "capped": True, "maxSize": bad}, {})

    def test_scaled_capacity_and_independent_retention_check(self):
        step = oplog.capacity(1024, scale=1)
        reply = {"ok": 1, "ns": "local.oplog.rs", "capped": True, "maxSize": Long(1024 * oplog.MIB)}
        check(step.expect, reply, {})
        for bad in ({"maxSize": 1024}, {"capped": False}, {"ns": "contract.oplog.rs"}):
            with self.assertRaises(Violation):
                check(step.expect, {**reply, **bad}, {})
        with self.assertRaises(Violation):
            check(oplog.retention(1.5).expect, {"ok": 1, "oplogTruncation": {"oplogMinRetentionHours": 1}}, {})
        for change in (oplog.resize(hours=-0.25), oplog.resize(size=989.0), oplog.resize(size=1024.0, db="work")):
            with self.assertRaises(Violation):
                check(change.expect, {"ok": 1}, {})

    def test_notes_preserve_payload_and_require_unique_monotone_timestamps(self):
        body = {"msg": "example", "tag": [1, 2]}
        entry = {"op": "n", "ns": "", "o": body, "ts": Timestamp(13), "t": Long(1), "wall": Millis(20)}
        step = oplog.lookup(body, "second", "first")
        env = {"first": Timestamp(12)}

        def response(rows):
            return {"ok": 1, "cursor": {"ns": "local.oplog.rs", "id": Long(0), "firstBatch": rows}}

        for wrong in ({"o": {}}, {"op": "i"}, {"ns": "example.x"}, {"ts": Timestamp(11)},
                      {"ts": Timestamp(12)}, {"ts": 13}, {"wall": 20}):
            with self.assertRaises(Violation):
                check(step.expect, response([{**entry, **wrong}]), env)
            self.assertNotIn("second", env)
        for rows in ([], [entry, entry]):
            with self.assertRaises(Violation):
                check(step.expect, response(rows), env)
        check(step.expect, response([entry]), env)
        self.assertEqual(env["second"], Timestamp(13))
