"""Call boundaries in a private program never repair a rejected wire exchange."""

from copy import deepcopy
from dataclasses import replace
import json
from types import SimpleNamespace
import socket
import unittest
from unittest.mock import patch

import driver
import driver_model
import peer_calls
import reference_report
import rule_evidence
from mongo80 import client_metadata, grid_rejection


class PeerCallTests(unittest.TestCase):
    def setUp(self):
        self.case = grid_rejection.CASES[0]
        self.plan, self.script = self.case.compile()
        self.scope = peer_calls.selected(self.case, self.plan, self.script)
        self.site = {"phase": "extra", "prior": self.scope.total}
        self.values = [dict(s.expect.fields) for s in self.plan.steps]
        self.values[3] = {"success": False, "events": [], "error": {"code": 121}}
        self.detail = peer_calls.diagnose(self.plan, self.scope, self.site, 4, self.values)

    def test_exact_plan_and_final_request_required(self):
        self.assertEqual(self.scope.step, 4)
        self.assertEqual(self.detail["matchedBefore"], 3)
        self.assertEqual(self.detail["matchedCleanup"], 5)
        self.assertEqual(self.detail["result"], "different")
        self.assertIsNone(peer_calls.selected(self.case, self.plan, self.script[1:]))
        for bad in (replace(self.plan, name="other"), replace(self.plan, steps=self.plan.steps[:-1]),
                    replace(self.plan, steps=(*self.plan.steps[:-1], self.plan.steps[0]))):
            self.assertIsNone(peer_calls.selected(self.case, bad, self.script))
        for i in (0, 1, 3, 5, 9, None):
            self.assertIsNone(peer_calls.diagnose(self.plan, self.scope, self.site, i, self.values))
        for phase, prior in (("extra", self.scope.total - 1), ("request", -1), ("unknown", 0)):
            self.assertFalse(self.scope.includes(phase, prior))
        for case in client_metadata.CASES:
            plan, script = case.compile()
            if sum(s.command == "ping" for s in plan.steps) == 2:
                self.assertIsNone(peer_calls.selected(case, plan, script))

    def test_require_every_local_result_and_forbid_lost_frames(self):
        for i in (0, 2, 4, 6, 8):
            broken = self.values.copy()
            broken[i] = {**broken[i], "success": False}
            self.assertIsNone(peer_calls.diagnose(self.plan, self.scope, self.site, 4, broken))
        for values in (self.values[1:], self.values + [{}]):
            self.assertIsNone(peer_calls.diagnose(self.plan, self.scope, self.site, 4, values))
        self.values[3] = peer_calls.MALFORMED
        entry = peer_calls.diagnose(self.plan, self.scope, self.site, 4, self.values)
        self.assertEqual(entry["result"], "invalidBSON")

    def test_incomplete_frame_cannot_be_treated_as_an_isolated_bad_document(self):
        for blob, complete in ((b"", False), (b"\x04\x00\x00\x00", False),
                               (b"\x06\x00\x00\x00\x00", False), (b"\x05\x00\x00\x00\xff", True)):
            with self.subTest(blob=blob):
                a, b = socket.socketpair()
                with a, b:
                    a.sendall(blob)
                    a.shutdown(socket.SHUT_WR)
                    with self.assertRaises(driver.MalformedReply) as caught:
                        driver.cursor_reply(b, 4)
                    self.assertEqual(caught.exception.complete, complete)

    def test_live_probe_marks_only_the_current_call(self):
        peer = SimpleNamespace(server_address=("127.0.0.1", 27017), errors=[], interrupted=None)
        seen = []

        def advance():
            seen.append(peer.active)
            if peer.active == 4:
                peer.interrupted = peer.active
                peer.errors.append(driver_model.PeerMismatch("bad", "extra", self.scope.total))
                raise driver.MalformedReply(4, "bad message", complete=True)
            return self.values[peer.active - 1]

        with patch.object(driver, "_live_calls") as live:
            live.return_value.__enter__.return_value = advance
            items = peer_calls.invoke(None, peer, self.plan, self.scope)
            self.assertIs(items[3], peer_calls.MALFORMED)
            self.assertIsNone(peer.active)
            self.assertEqual(seen, list(range(1, 10)))
            for bad in (driver.MalformedReply(4, "truncated"), driver.MalformedReply(1, "bad", complete=True)):
                live.return_value.__enter__.return_value = unittest.mock.Mock(side_effect=bad)
                with self.assertRaises(driver.MalformedReply):
                    peer_calls.invoke(None, peer, self.plan, self.scope)

    def test_rejected_connection_must_precede_a_greeting_in_the_same_call(self):
        first = driver_model.PeerMismatch("request", "request", 5)
        peer = SimpleNamespace(interrupted=2, errors=[first, peer_calls.RejectedConnection(2)])
        self.assertTrue(peer_calls.same_interruption(peer))
        for error in (peer_calls.RejectedConnection(3), peer_calls.RejectedConnection(None),
                      driver_model.PeerMismatch("request", "request", 5), ValueError("unexpected reconnect")):
            peer.errors[1] = error
            self.assertFalse(peer_calls.same_interruption(peer))
        detail = peer_calls.diagnose(self.plan, self.scope, self.site, 4, self.values, refused=1)
        self.assertEqual(detail["refusedConnections"], 1)
        peer_calls.valid("grid-reject", self.plan, self.site, detail)
        for invalid in (True, -1, 1.0, None):
            with self.assertRaises(ValueError):
                peer_calls.valid("grid-reject", self.plan, self.site, {**detail, "refusedConnections": invalid})

    def test_peer_failure_retained_and_rules_earn_no_credit(self):
        error = driver_model.PeerMismatch("invalid frame", "extra", self.scope.total)
        error.calls = self.detail
        report = {"cases": {}, "failures": [], "suite": "grid-reject"}
        with patch.object(driver_model, "exercise", side_effect=error), patch("builtins.print"):
            driver_model.evaluate(None, [(self.case, self.plan, self.script)], report)
        summary = reference_report.driver_summary([self.plan], report)
        stored = json.loads(json.dumps(report, sort_keys=True))
        self.assertEqual(reference_report.driver_summary([self.plan], stored), summary)
        self.assertEqual((summary["passed"], summary["failed"]), (0, 1))
        counts = summary["calls"]
        self.assertEqual((counts["total"], counts["matched"], counts["peerInterrupted"],
                          counts["failed"], counts["unattributed"]), (9, 8, 1, 0, 0))
        self.assertEqual(summary["failures"][0]["peerMismatch"], self.site)
        credits = rule_evidence.Credits()
        credits.driver([self.plan], report)
        rules = {r: {"layer": "client"} for s in self.plan.steps for r in s.rules}
        self.assertEqual(credits.summary(rules)["withCredit"], 0)
        for change in ({"matchedBefore": 4}, {"matchedCleanup": 6}, {"matchedBefore": True}, {"result": "pass"},
                       {"call": {**self.detail["call"], "step": 3}}, {"extra": True}):
            bad = deepcopy(report)
            bad["failures"][0]["peerCalls"].update(change)
            with self.assertRaises(ValueError):
                reference_report.driver_summary([self.plan], bad)
        bad = deepcopy(report)
        del bad["failures"][0]["peerMismatch"]
        with self.assertRaises(ValueError):
            reference_report.driver_summary([self.plan], bad)
