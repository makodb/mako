from dataclasses import replace
import unittest
from unittest.mock import MagicMock, Mock, patch

import contract
from mongo80 import fields, interrupt
from mongo80.terms import Kind, Ref, Violation, check, resolve
import run
import wire


class InterruptTests(unittest.TestCase):
    def setUp(self):
        self.plan = interrupt.interrupted()
        self.wait, self.reject, self.live, self.kill, self.write, self.done = self.plan.steps[2:8]
        self.row = {"opid": 27, "ns": interrupt.NS, "op": "insert", "active": True,
                    "command": {"insert": "reports", "comment": interrupt.TAG}}
        self.ready = {"ok": 1, "fsyncLock": True, "inprog": [self.row]}

    def test_wait_only_for_an_empty_result_never_bind_an_ambiguous_operation(self):
        pending = {**self.ready, "inprog": []}
        env = {}
        with patch.object(wire.time, "sleep"), patch.object(wire, "observe", side_effect=[pending, self.ready]):
            wire.exchange(None, 3, self.wait, env)
        for step in (self.reject, self.kill):
            self.assertEqual(resolve(step.request, env)["op"], 27)
        for invalid in ([self.row, self.row], [{**self.row, "opid": True}],
                        [{**self.row, "command": {"insert": "reports", "comment": "other"}}],
                        [{**self.row, "active": False}], [{**self.row, "ns": "wrong.collection"}]):
            with patch.object(wire, "observe", return_value={**self.ready, "inprog": invalid}) as query:
                attempt = {}
                with self.assertRaises(Violation):
                    wire.exchange(None, 3, self.wait, attempt)
                query.assert_called_once()
                self.assertEqual(attempt, {})

    def test_numeric_reference_is_checked_on_resolution(self):
        ref = self.kill.request["op"]
        self.assertTrue(fields.compatible("number", ref))
        self.assertFalse(fields.compatible("number", Ref("untyped")))
        self.assertFalse(fields.compatible("number", Ref("string", Kind.STRING)))
        with self.assertRaises(Violation):
            resolve(ref, {interrupt.TOKEN: "27"})

    def test_reject_any_unowned_write_or_literal_operation_id(self):
        for step, replacement in ((self.write, replace(self.write, start_before=1)),
                                  (self.wait, replace(self.wait, pending=None)),
                                  (self.kill, replace(self.kill, request={**self.kill.request, "op": 27}))):
            altered = tuple(replacement if s is step else s for s in self.plan.steps)
            with self.assertRaisesRegex(ValueError, "private interruption schedule"):
                contract.validate([replace(self.plan, steps=altered)], contract.rulebook())

    def test_no_premature_completion_or_matched_write(self):
        check(self.write.expect, {"ok": 0, "code": 11601, "errmsg": "interrupted"}, {})
        for invalid in ({"ok": 1, "n": 1}, {"ok": 0, "code": 50, "errmsg": "timeout"}):
            with self.assertRaises(Violation):
                check(self.write.expect, invalid, {})
        after = self.plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(after, [{"_id": 1}, {"_id": 3}])

    def test_two_connections_and_one_completion_per_step(self):
        primary, worker = MagicMock(), MagicMock()
        sent = []

        def ordinary(connection, number, step, env):
            self.assertIs(connection, primary.__enter__.return_value)
            sent.append(number)

        def dispatch(connection, number, step, env):
            self.assertIs(connection, worker.__enter__.return_value)
            self.assertIs(step, self.write)
            sent.append(number)

        def receive(connection, number):
            self.assertIs(connection, worker.__enter__.return_value)
            sent.append(-number)
            return {"ok": 0, "code": 11601, "errmsg": "interrupted"}

        report = {"failures": [], "passedHistories": 0, "passedSteps": 0}
        with patch.object(wire, "connect", side_effect=[primary, worker]), patch.object(
                wire, "exchange", side_effect=ordinary), patch.object(wire, "dispatch", side_effect=dispatch), \
                patch.object(wire, "receive", side_effect=receive):
            run.execute("memory", [self.plan], Mock(profile="standalone"), report, None)
        self.assertEqual(sent, [1, 2, 7, 3, 4, 5, 6, -7, 8, 9, 10, 11, 12])
        self.assertEqual(report["passedSteps"], 12)
        self.assertEqual(report["passedHistories"], 1)
        for socket in (primary, worker):
            socket.__exit__.assert_called_once()
