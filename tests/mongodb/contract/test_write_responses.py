import unittest

import contract
import driver_model
import sources
import wire
from mongo80 import write_responses
from mongo80.terms import Unsupported, Violation, check


class ErrorResponses(unittest.TestCase):
    def test_wire_and_cursor_each_require_duplicate_details(self):
        raw, client = contract.compile_plans("merge-collision")
        for call, expected in ((raw.steps[1], raw.steps[1].expect),
                               (client.steps[1], client.steps[1].expect.fields["errorReply"])):
            self.assertEqual(call.command, "aggregate")
            body = {"ok": 0, "errmsg": "duplicate", "code": 11000, "keyPattern": {"_id": 1}, "keyValue": {"_id": 2}}
            check(expected, body, {})
            for field in ("keyValue", "keyPattern", "code"):
                with self.assertRaises(Violation):
                    check(expected, {k: v for k, v in body.items() if k != field}, {})
            with self.assertRaises(Violation):
                check(expected, {**body, "keyValue": {"_id": 1}}, {})
        self.assertEqual(client.steps[1].expect.fields["rows"], [])
        self.assertEqual(client.steps[-1].expect.fields["rows"], client.steps[0].request["documents"])

    def test_single_failure_is_required(self):
        item, = sources.rows("merge_collision")
        with self.assertRaises(Unsupported):
            write_responses.cursor({**item, "documents": [{"_id": 1}]})
        with self.assertRaises(Unsupported):
            write_responses.wire({**item, "expectError": {}})

    def test_command_errors_have_independent_raw_replies(self):
        for case in write_responses.CASES:
            plan, (reply,) = case.compile()
            step, = (s for s in plan.steps if s.command)
            result = step.expect.fields["reply"]
            check(result, {"errorReplies": [reply]}, {})
            for bad in (reply, {"errorReplies": []}, {"errorReplies": [reply, reply]},
                        {"errorReplies": [{**reply, "code": 13}]}):
                with self.assertRaises(Violation):
                    check(result, bad, {})

    def test_wrong_sequence_invalidates_the_request(self):
        case = write_responses.Case("insertOne")
        plan, _ = case.compile()
        event, = plan.steps[0].expect.fields["events"]
        cmd = {**event["command"].fields, "$db": event["database"]}
        driver_model.verify_sequences(wire.frame(1, cmd, ("documents",)), event, case.hello(), {},
                                      "insert", {"documents"})
        with self.assertRaises(Violation):
            driver_model.verify_sequences(wire.frame(1, cmd, ("documents",)), event, case.hello(), {},
                                          "insert", {"updates"})
