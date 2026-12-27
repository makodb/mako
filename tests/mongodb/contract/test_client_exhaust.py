from dataclasses import replace
from io import BytesIO
import unittest
from unittest.mock import Mock, patch

import contract
import driver_model
from mongo80 import client_exhaust as model
from mongo80.terms import Long, Unsupported, Violation, check
import wire


def request(turn, ident, flags=None, **changes):
    fields = dict(turn.request["command"].fields)
    if turn.request["name"] == "find" and "sort" in fields:
        fields["batchSize"] = 2
    fields.update(changes)
    return wire.frame(ident, {**fields, "$db": "contract"}, flags=turn.flags if flags is None else flags)


def connection(script):
    incoming = [request(turn, seq) for seq, turn in enumerate(script, 100) if turn.request is not None]
    return Mock(recv=BytesIO(b"".join(incoming)).read)


class ClientStreamModelTests(unittest.TestCase):
    def test_flag_check_and_receive_checks_cannot_share_credit(self):
        rules = contract.rulebook()
        registry = contract.driver_cases(rules)
        self.assertNotIn("client.exhaust_flag", registry["mandatoryReviews"])
        self.assertNotIn("client.exhaust_receive", registry["mandatoryReviews"])
        self.assertEqual(registry["suites"]["exhaust"]["cases"], [c.name for c in model.CASES])
        for case in model.CASES:
            plan, script = case.compile()
            self.assertTrue(all(s.rules == case.rules and s.request["api"] == model.API for s in plan.steps))
            self.assertEqual(script[0].request, plan.steps[0].expect.fields["events"][0])
            self.assertEqual(plan.steps[0].request["opts"]["exhaust"], True)
            self.assertEqual(case.handoffs is None and not case.release, "client.exhaust_flag" in case.rules)
            self.assertEqual(case.release, "client.exhaust_find_261" in case.rules)
            self.assertEqual(case.handoffs is None, len(script) == 1)
        rules["client.exhaust_receive"] = {**rules["client.exhaust_receive"], "commands": ["insert"]}
        with self.assertRaisesRegex(ValueError, "wrong driver model rule"):
            contract.driver_cases(rules)

    @patch("driver_model.select.select", return_value=([], [], []))
    def test_each_handoff_replies_to_last_request_or_previous_push(self, _select):
        self.assertEqual(len(model.CASES), 10)
        for case in model.CASES[2:]:
            plan, script = case.compile()
            sock = connection(script)
            pushed = sum(case.handoffs)
            self.assertEqual(driver_model.cursor_exchange(sock, script), (6 - pushed, pushed))
            self.assertEqual(sock.sendall.call_count, 6)
            for i, (turn, call) in enumerate(zip(script, sock.sendall.call_args_list, strict=True)):
                previous = i + 1 if i and script[i - 1].more else 100 + i
                data, seq, more = wire.message(call.args[0], previous, (), allow_more=True)
                self.assertEqual((data, seq, more), (turn.reply, i + 2, turn.more))
            self.assertEqual(tuple(x.more for x in script[1:4]), case.handoffs)
            self.assertEqual(plan.steps[0].expect.fields["rows"], model.rows())
            self.assertEqual(plan.steps[1].expect.fields["rows"], model.rows()[-1:])
            self.assertEqual([e["name"] for e in plan.steps[0].expect.fields["events"]],
                             ["find", "getMore", "getMore", "getMore", "getMore"])

    def test_initial_flag_verdict_is_strict_and_other_flags_are_always_rejected(self):
        for case in model.CASES:
            first = case.compile()[1][0]
            driver_model.verify_cursor_request(request(first, 9), first)
            if case.handoffs is None:
                with self.assertRaisesRegex(Violation, "find flags"):
                    wrong = 0 if case.release else model.ALLOWED
                    driver_model.verify_cursor_request(request(first, 9, wrong), first)
            else:
                driver_model.verify_cursor_request(request(first, 9, model.ALLOWED), first)
            for value in (1, 2, 4, 1 << 17, model.ALLOWED | 2):
                with self.assertRaises(Violation):
                    driver_model.verify_cursor_request(request(first, 9, value), first)

    def test_explicit_refresh_checks_handle_type_namespace_and_permission(self):
        script = model.CASES[-1].compile()[1]
        turn = script[1]
        for data in (None, bytes(20), request(turn, 5, 0), request(turn, 5, getMore=123),
                     request(turn, 5, getMore=Long(333)), request(turn, 5, collection="wrong"),
                     request(turn, 5, exhaust=True), request(turn, 5) + bytes(1),
                     request(script[0], 5, model.ALLOWED)):
            with self.assertRaises(Violation):
                driver_model.verify_cursor_request(data, turn)
        with self.assertRaises(Violation):
            driver_model.verify_cursor_request(request(script[-1], 6, model.ALLOWED), script[-1])
        events = script[1].request
        changed = {**events, "command": {**events["command"].fields, "getMore": Long(124)}}
        with self.assertRaises(Violation):
            check(events, changed, {})

    def test_invalid_script_and_premature_client_activity_are_rejected(self):
        for invalid in ((), (0, 0, 0), (True, False), (True,) * 4, [True] * 3):
            with self.assertRaises(Unsupported):
                model.Case(invalid)
        script = model.CASES[-1].compile()[1]
        with self.assertRaises(Unsupported):
            replace(script[4], more=True)
        with self.assertRaises(Unsupported):
            replace(script[0], request=None)
        with self.assertRaisesRegex(Violation, "preceding"):
            driver_model.cursor_exchange(Mock(), script[2:])
        with self.assertRaisesRegex(Violation, "unterminated"):
            driver_model.cursor_exchange(connection(script), script[:2])
        with patch("driver_model.select.select", return_value=([object()], [], [])):
            with self.assertRaisesRegex(Violation, "client sent or closed"):
                driver_model.cursor_exchange(connection(script), script)
