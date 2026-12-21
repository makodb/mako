from dataclasses import replace
import unittest

import contract
from mongo80 import callback_client as cb
from mongo80.terms import Long, Unsupported, Violation, check


class CallbackTests(unittest.TestCase):
    def test_every_retry_restarts_number_and_first_statement(self):
        for program in cb.PROGRAMS:
            plan = cb.history(program)
            call, = (s for s in plan.steps if s.request["api"] == cb.API)
            fields = call.expect.fields
            events = fields["events"]
            self.assertEqual(fields["attempts"], len(program) if program != ("refuse",) else 0)
            self.assertEqual(len(events), 2 * fields["attempts"])
            for offset in range(0, len(events), 2):
                first, completion = events[offset:offset + 2]
                attempt = 1 + offset // 2
                cmd = first["command"].fields
                self.assertTrue(cmd["startTransaction"])
                self.assertEqual(cmd["readConcern"], {"level": "snapshot"})
                self.assertEqual(cmd["documents"], [{"_id": attempt}])
                self.assertEqual(cmd["txnNumber"], Long(attempt))
                self.assertIs(type(cmd["txnNumber"]), Long)
                self.assertEqual(completion["command"].fields["txnNumber"], Long(attempt))
                commit = program[attempt - 1] in ("return", "commit", "uncertain")
                self.assertEqual(completion["name"], "commitTransaction" if commit else "abortTransaction")

    def test_only_a_commit_keeps_an_insert_even_when_the_application_reports_failure(self):
        for program in cb.PROGRAMS:
            plan = cb.history(program)
            result, = (s.expect.fields for s in plan.steps if s.command == "find")
            survives = program[-1] in ("return", "commit", "uncertain")
            expected = [{"_id": 0}]
            if survives:
                expected.append({"_id": len(program)})
            check(result["rows"], expected, {})
            with self.assertRaises(Violation):
                check(result["rows"], [*expected, {"_id": 1}], {})
            fields, = (s.expect.fields for s in plan.steps if s.request["api"] == cb.API)
            self.assertEqual(fields["success"], program[-1] in ("return", "commit", "abort"))
            if program == ("uncertain",):
                self.assertIn("UnknownTransactionCommitResult", fields["reply"]["errorLabels"])

    def test_only_registered_programs_and_attempts(self):
        with self.assertRaises(Unsupported):
            cb.history(("retry",))
        plan = cb.histories()[0]
        steps = tuple(replace(s, request={**s.request, "actions": ["retry"]})
                      if s.request["api"] == cb.API else s for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "invalid callback program"):
            contract.validate([replace(plan, steps=steps)], contract.rulebook(), "client")
