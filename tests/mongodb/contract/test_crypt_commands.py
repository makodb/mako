"""Client-side classification has no monitor, dispatch or KMS evidence."""

from dataclasses import replace
import unittest

import contract
import driver
import sources
from mongo80 import crypt_commands as cases
from mongo80.terms import Violation, check, same_pattern


class CommandClassification(unittest.TestCase):
    def test_published_input_and_message_preserve_the_gate(self):
        plan = cases.history()
        case, = [r for r in sources.rows("conditional") if r.get("explicitCheck") == "commandClassification"]
        self.assertEqual(case["requires"], ["automaticQueryAnalysis", "aws"])
        self.assertEqual(case["explicitHistory"], plan.name)
        op, = case["operations"]
        first, failure, last = plan.steps
        self.assertTrue(same_pattern(first, last))
        self.assertEqual(op["arguments"]["command"], failure.request["contextInput"])
        for step in plan.steps:
            self.assertEqual(step.request["api"], cases.API)
            self.assertNotIn("command", step.request)
            self.assertIsNone(step.command)
            self.assertEqual(step.expect.fields["events"], [])
        error = {"type": 1, "message": op["expectError"]["errorContains"]}
        output = {"success": False, "shared": False, "events": [], "state": 0, "error": error}
        check(failure.expect, output, {})
        for change in ({"error": {**error, "message": "other"}}, {"shared": True}, {"state": 5},
                       {"output": {}}, {"events": [{"name": "killOp"}]}):
            with self.assertRaises(Violation):
                check(failure.expect, {**output, **change}, {})

    def test_altered_input_cannot_reach_adapter(self):
        plan = cases.history()
        first, failure, last = plan.steps
        request = {**failure.request, "contextInput": {"killOp": 1, "op": 100}}
        altered = replace(plan, steps=(first, replace(failure, request=request), last))
        with self.assertRaisesRegex(ValueError, "unregistered"):
            contract.validate([altered], {}, "client")
        with self.assertRaises(ValueError):
            driver.connection_string(27017, altered, None)
        result = {"success": True, "state": 5, "terminal": 6, "events": [], "shared": False,
                  "finalized": True, "output": {"ping": 1}}
        check(first.expect, result, {})
        for change in ({"terminal": 5}, {"output": {"pong": 1}}, {"finalized": False}):
            with self.assertRaises(Violation):
                check(first.expect, {**result, **change}, {})
