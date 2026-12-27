from dataclasses import replace
from pathlib import Path
import socket
import struct
import subprocess
import unittest
from unittest.mock import Mock, patch

import contract
import matrix
from mongo80 import lifecycle
from mongo80.terms import Violation, check, ok
import run
import shutdown_target
import targets
import wire


def response(status):
    body = wire.frame(3, {"ok": status})
    return body[:8] + struct.pack("<i", 7) + body[12:]


def owned():
    target = targets.Deployment("durable", "unused", Path("unused"), lifecycle.PROFILE)
    target.endpoint = targets.Endpoint(Mock(), 1234)
    target.endpoint.proc.poll.return_value = None
    target.endpoint.proc.wait.return_value = 0
    return target


def deliver(target, payload):
    local, remote = socket.socketpair()
    with local, remote:
        remote.sendall(payload)
        remote.shutdown(socket.SHUT_WR)
        shutdown_target.execute(target, local, 7, lifecycle.terminate(), {})


class ShutdownTests(unittest.TestCase):
    def test_exit_does_not_assume_a_reply(self):
        step = lifecycle.terminate()
        self.assertEqual(matrix.outcome(step.expect), "exit")
        for payload in (b"", response(1)):
            target = owned()
            deliver(target, payload)
            target.endpoint.proc.wait.assert_called_once()
            self.assertTrue(target.endpoint.stopped)
        for payload in (response(0), response(1)[:-1], response(1) + b"extra", response(1)[:1]):
            target = owned()
            with self.assertRaises(Violation):
                deliver(target, payload)
            self.assertFalse(target.endpoint.stopped)

    def test_eof_cannot_hide_a_crash_or_a_live_process(self):
        for status in (1, -9, None, False):
            target = owned()
            target.endpoint.proc.wait.return_value = status
            with self.assertRaises(Violation):
                deliver(target, b"")
            self.assertFalse(target.endpoint.stopped)
        target = owned()
        target.endpoint.proc.wait.side_effect = subprocess.TimeoutExpired("owned", 20)
        with self.assertRaises(Violation):
            deliver(target, b"")
        with self.assertRaises(Violation):
            lifecycle.verify(lifecycle.terminate(), None, False, 0)

    def test_process_handle_must_be_owned_and_running(self):
        target = owned()
        target.profile = "standalone"
        with self.assertRaises(ValueError):
            deliver(target, b"")
        target.profile = lifecycle.PROFILE
        target.endpoint.proc.poll.return_value = 0
        with self.assertRaises(Violation):
            deliver(target, b"")

    def test_clean_reopen_never_signals_the_process(self):
        target = owned()
        with patch.object(target, "_start") as start:
            with self.assertRaises(targets.StartupError):
                target.reopen()
            target.endpoint.stopped = True
            with self.assertRaises(targets.StartupError):
                target.reopen()
            target.endpoint.proc.poll.return_value = 0
            target.reopen()
            start.assert_called_once_with()
        target.endpoint.proc.kill.assert_not_called()
        target.endpoint.proc.terminate.assert_not_called()

    def test_only_the_clean_exit_proves_this_recovery_boundary(self):
        plan = lifecycle.recovery()
        contract.recovery_boundary(plan, 2)
        write, stop, read = plan.steps
        self.assertEqual(write.request["writeConcern"], {"w": 1})
        self.assertTrue(read.reopen_before)
        with self.assertRaises(Violation):
            check(read.expect, {"ok": 1, "cursor": {"id": 0, "ns": "lifecycle.reports", "firstBatch": []}}, {})
        changed = replace(plan, steps=(write, replace(stop, expect=ok()), read))
        with self.assertRaises(ValueError):
            contract.recovery_boundary(changed, 2)
        with self.assertRaisesRegex(ValueError, "private shutdown"):
            contract.validate([changed], contract.rulebook())

    def test_rejections_leave_the_client_usable(self):
        groups = list(run.deployments(run.selected("shutdown", None)))
        self.assertEqual(len(groups), 5)
        self.assertTrue(all(len(group) == 1 for _, group in groups))
        rejected = lifecycle.histories()[0]
        self.assertEqual(rejected.steps[-1].command, "ping")
        driver = lifecycle.denied()
        self.assertEqual(driver.steps[-1].command, "connectionStatus")
        with self.assertRaises(Violation):
            check(driver.steps[-2].expect.fields["reply"], {"ok": 0, "code": 1, "errmsg": "failed"}, {})
