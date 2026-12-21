from dataclasses import replace
from io import BytesIO
from types import SimpleNamespace
from threading import Lock
import unittest
from unittest.mock import MagicMock, patch

import contract
import loss
from mongo80.histories import seed
from mongo80.terms import Binary, Long, Violation, check
import run
from test_wire import response
import wire


class LossTests(unittest.TestCase):
    def test_lost_initial_read_retries_only_if_enabled_and_preserves_identity(self):
        for command, enabled in (("find", True), ("aggregate", True), ("find", False)):
            plan = run.selected("retry", f"driver-retry_{command}_{enabled}")[-1]
            call = plan.steps[-2]
            fields = call.expect.fields
            self.assertIs(plan.retry_reads, enabled)
            self.assertIs(fields["success"], enabled)
            self.assertEqual(fields["rows"], sorted(seed(), key=lambda d: d["_id"]) if enabled else [])
            self.assertEqual(fields["events"], [fields["events"][0]] * (2 if enabled else 1))
            self.assertIn("lsid", fields["events"][0]["command"].fields)
            with self.assertRaisesRegex(ValueError, "reply-loss schedule"):
                contract.validate([replace(plan, retry_reads=not enabled)], contract.rulebook(), "client")

    def test_lost_continuation_permits_only_cleanup_for_the_original_cursor(self):
        plan = run.selected("retry", "driver-retry_getMore_True")[-1]
        call = plan.steps[-2]
        collection = call.request["collection"]
        session = Binary(b"a" * 16, 4)

        def event(name, value, **fields):
            cmd = {name: value, "lsid": {"id": session}, **fields}
            return {"name": name, "database": "contract", "command": cmd}

        first = event("find", collection, filter={}, sort={"_id": 1}, batchSize=2)
        more = event("getMore", Long(7), collection=collection, batchSize=Long(2))
        close = event("killCursors", collection, cursors=[Long(7)])
        pattern = call.expect.fields["events"]
        for tail in ([], [close]):
            check(pattern, [first, more, *tail], {"explicit1": session})
        for tail in ([more], [close, close], [event("killCursors", collection, cursors=[Long(9)])]):
            with self.assertRaises(Violation):
                check(pattern, [first, more, *tail], {"explicit1": session})
        with self.assertRaises(Violation):
            check(call.expect.fields["rows"], sorted(seed(), key=lambda d: d["_id"])[:4], {})
        with self.assertRaises(Violation):
            check(call.expect.fields["error"], {"message": "query failed"}, {})

    def test_one_lost_response_is_still_checked(self):
        plan = next(p for p in contract.compile_plans("retry") if p.name == "driver-retry_lost_update")
        step = next(s for s in plan.steps if "dropReply" in s.request)
        initial, again = step.expect.fields["events"]
        self.assertEqual(initial, again)
        self.assertEqual(initial["command"].fields["txnNumber"], Long(2))
        pattern = step.expect.fields["interruptedReply"]
        check(pattern, {"ok": 1, "n": 1, "nModified": 1}, {})
        for bad in ({"ok": 0}, {"ok": 1, "n": 1, "nModified": 0},
                    {"ok": 1, "n": 1, "nModified": 1, "writeErrors": []}):
            with self.assertRaises(Violation):
                check(pattern, bad, {})
        with self.assertRaisesRegex(ValueError, "reply-loss schedule"):
            contract.validate([replace(plan, retry_writes=False)], contract.rulebook(), "client")

    def test_discard_exactly_once_and_forward_other_commands(self):
        server = SimpleNamespace(lock=Lock(), port=1, command="insert", discarded=None, errors=[],
                                 before=False, concern=None, skip=0, attempts=None)

        def send(request, reply):
            downstream = MagicMock()
            downstream.recv.side_effect = BytesIO(request).read
            upstream = MagicMock()
            upstream.__enter__.return_value = upstream
            upstream.recv.side_effect = BytesIO(reply).read
            with patch.object(wire, "connect", return_value=upstream):
                loss.Connection(downstream, None, server)
            upstream.sendall.assert_called_once_with(request)
            return downstream

        ping = wire.frame(71, {"ping": 1})
        request = wire.frame(71, {"insert": "c", "documents": [{"_id": 1}]}, "documents")
        hello = response({"ok": 1})
        write = response({"ok": 1, "n": 1})
        send(ping, hello).sendall.assert_called_once_with(hello)
        send(request, write).sendall.assert_not_called()
        self.assertEqual(server.discarded, {"ok": 1, "n": 1})
        send(request, write).sendall.assert_called_once_with(write)
        self.assertFalse(server.errors)

    def test_invalid_frames_cannot_trigger_the_fault(self):
        sock = MagicMock()
        sock.recv.side_effect = BytesIO(b"\xff\xff\xff\xff").read
        with self.assertRaisesRegex(Violation, "frame length"):
            loss.frame(sock)
        with self.assertRaises(Violation):
            loss.command(wire.frame(21, {"ping": 1})[:27])
