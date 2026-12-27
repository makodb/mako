from dataclasses import replace
import unittest

import contract
from mongo80 import name_calls as names
from mongo80.terms import Violation, check


class NamespaceCalls(unittest.TestCase):
    def test_getters_and_initial_result_must_survive_together(self):
        cursors, commands = names.histories()
        self.assertEqual((len(cursors.steps), len(commands.steps)), (6, 7))
        self.assertEqual([s.request["api"] for s in cursors.steps[1:]], ["mongoc_" + api for api in names.CURSORS])
        valid = cursors.steps[0]
        ok = {"events": [], "databaseName": "db", "collectionName": "coll.with.dots",
              "success": True, "cursorCreated": True}
        check(valid.expect, ok, {})
        for changes in ({"collectionName": "coll"}, {"cursorCreated": False}, {"error": {}},
                        {"events": [{"name": "find"}]}):
            with self.assertRaises(Violation):
                check(valid.expect, {**ok, **changes}, {})
        for step in (*cursors.steps[1:], *commands.steps):
            reply = {**step.expect.fields, "error": {"invalidNamespace": True, "message": 'invalid: contains "."'}}
            check(step.expect, reply, {})
            for changes in ({"databaseName": "wrong"}, {"success": True}, {"events": [{"name": "ping"}]},
                            {"error": {**reply["error"], "invalidNamespace": False}},
                            {"error": {**reply["error"], "message": "some other error"}}):
                with self.assertRaises(Violation):
                    check(step.expect, {**reply, **changes}, {})
            for field in ("streamCreated", "cursorCreated"):
                if field in reply:
                    with self.assertRaises(Violation):
                        check(step.expect, {**reply, field: False}, {})

    def test_do_not_bypass_normal_gridfs_or_stream_execution(self):
        _, commands = names.histories()
        for index in (4, 6):
            step = commands.steps[index]
            altered = replace(step, request={**step.request, "database": "valid"})
            plan = replace(commands, steps=(*commands.steps[:index], altered, *commands.steps[index + 1:]))
            with self.assertRaisesRegex(ValueError, "namespace observation"):
                contract.validate([plan], contract.rulebook(), "client")
