import unittest
from dataclasses import replace

import run
from mongo80 import date_input_cases as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


class SundaySyntax(unittest.TestCase):
    def test_same_dates_and_conflicting_syntax_readings(self):
        wire = {p.name: p for p in cases.histories()}
        client = {p.name: p for p in stable_client.ordinary(cases.clients())}
        for label in cases.WEEK_LABELS:
            raw, monitored = wire["aggregate-parse_" + label], client["driver-date_input_" + label]
            for plan in (raw, monitored):
                self.assertTrue(run.independent_tail(plan, 2))
                self.assertFalse(run.independent_tail(plan, 1))
                wrong = replace(plan, steps=(*plan.steps[:2], plan.steps[0]))
                self.assertFalse(run.independent_tail(wrong, 2))
            q, call = raw.steps[1], monitored.steps[1]
            self.assertEqual(q.review.rule, "date.week_invalid")
            self.assertEqual(call.review.rule, "client.week_invalid")
            self.assertTrue(same_pattern(q.expect.fields["cursor"].fields["firstBatch"], call.expect.fields["rows"]))
            self.assertTrue(same_pattern(call.expect.fields["events"], call.review.expect.fields["events"]))
            self.assertTrue(same_pattern(q.review.expect, call.review.expect.fields["errorReply"]))
            self.assertEqual(monitored.steps[-1].expect.fields["rows"], raw.steps[0].request["documents"])
        for plan in (wire["aggregate-parse_incomplete_control"], client["driver-date_input_incomplete_control"]):
            self.assertIsNone(getattr(plan.steps[1], "review", None))
            self.assertEqual(plan.steps[2].command, "find")

    def test_server_reply_and_cursor_error_must_both_be_present(self):
        call = next(h for h in cases.clients() if h.name.endswith("_sunday")).steps[1]
        event, = call.expect.fields["events"]
        reply = {"ok": 0, "code": 18536, "errmsg": "invalid directive"}
        error = {"domain": "server", "code": 18536, "message": "invalid directive"}
        value = {"events": [{**event, "command": event["command"].fields}], "success": False, "rows": [],
                 "error": error, "errorReply": reply}
        check(call.review.expect, value, {})
        with self.assertRaises(Violation):
            check(call.expect, value, {})
        for wrong in ({"rows": [{"_id": 1}]}, {"error": {**error, "domain": "client"}}, {"errorReply": {}},
                      {"error": {**error, "code": 241}}, {"errorReply": {**reply, "code": 241}},
                      {"errorReply": {**reply, "cursor": {}}}, {"events": []}, {"success": True}):
            with self.assertRaises(Violation):
                check(call.review.expect, {**value, **wrong}, {})
