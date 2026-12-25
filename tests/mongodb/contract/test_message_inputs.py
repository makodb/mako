"""Compare wire projection and caller ownership on generic C commands."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
from mongo80 import message_inputs as model
from mongo80.terms import Long, Violation, check, same_pattern


class MessageInputs(unittest.TestCase):
    def test_both_greetings_cross_every_codec_and_each_return(self):
        plans = model.histories()
        self.assertEqual(len(plans), 8)
        modes = set()
        for plan in plans:
            insert, update, delete, failed, read = steps = plan.steps[-5:]
            modes.add((any(s.request["api"] == "mongoc_client_set_server_api" for s in plan.steps),
                       read.expect.fields["transport"]["requests"][0]["codec"]))
            self.assertEqual([s.command for s in steps], ["insert", "update", "delete", "find", "find"])
            self.assertFalse(failed.expect.fields["success"])
            self.assertTrue(read.expect.fields["success"])
            for s in steps:
                self.assertIs(s.request["compareInput"], True)
                self.assertIs(s.expect.fields["unchanged"], True)
                self.assertNotIn("$db", s.request["command"])
                self.assertNotIn("apiVersion", s.request["command"])
            valid = insert.expect.fields["events"][0]
            command = deepcopy(valid["command"].fields)
            event = {**valid, "command": command}
            reply = {"events": [event], "success": True, "reply": {"ok": 1, "n": 3}, "unchanged": True}
            check(insert.expect, reply, {})
            with self.assertRaises(Violation):
                check(insert.expect, {**reply, "unchanged": False}, {})
            self.assertIs(type(command["documents"][0]["n"]), Long)
            command["documents"][0]["n"] = 0
            with self.assertRaises(Violation):
                check(insert.expect, reply, {})
        self.assertEqual(modes, {(a, c) for a in (True, False) for c in (None, *model.codecs.IDS.values())})

    def test_only_array_placement_changes_in_the_alternative(self):
        for plan in model.histories():
            read = plan.steps[-1]
            original = read.expect.fields["transport"]
            alternate = read.review.expect.fields["transport"]
            self.assertEqual(read.review.rule, model.SEQUENCES)
            self.assertTrue(same_pattern(read.expect,
                replace(read.review.expect, fields={**read.review.expect.fields, "transport": original})))
            self.assertEqual(original["handshakes"], alternate["handshakes"])
            for i, (body, split) in enumerate(zip(original["requests"], alternate["requests"], strict=True)):
                if i >= 3:
                    self.assertTrue(same_pattern(body, split))
                    continue
                actual = {**body, "body": body["body"].fields}
                other = {**split, "body": split["body"].fields}
                self.assertEqual(body["sequences"], {})
                self.assertEqual(len(split["sequences"]), 1)
                self.assertEqual({**other["body"], **other["sequences"]}, actual["body"])
                check(body, actual, {})
                check(split, other, {})
                with self.assertRaises(Violation):
                    check(body, other, {})
                with self.assertRaises(Violation):
                    check(split, actual, {})

    def test_omitting_comparison_is_not_a_registered_program(self):
        plan = model.program("zlib", True)
        self.assertTrue(contract.registered_compression(plan, "client"))
        call = plan.steps[-1]
        changed = replace(call, request={k: v for k, v in call.request.items() if k != "compareInput"})
        self.assertFalse(contract.registered_compression(replace(plan, steps=(*plan.steps[:-1], changed)), "client"))
