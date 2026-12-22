from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import callback_client as cb, runner_callbacks as runner
from mongo80.terms import Long, Unsupported, Violation, check


class CallbackTests(unittest.TestCase):
    def test_the_concern_source_controls_the_effective_transaction(self):
        for origin, plan in zip(runner.ORIGINS, runner.histories(), strict=True):
            uri = driver.connection_string(27017, plan, None)
            self.assertEqual("&readConcernLevel=local&w=1" in uri, origin == "client")
            self.assertEqual(any("sessionSlot" in s.request for s in plan.steps), origin == "session")
            call, = (s for s in plan.steps if s.request["api"] == cb.API)
            self.assertEqual("w" in call.request, origin == "call")
            self.assertEqual("level" in call.request, origin == "call")
            body, finish = [e["command"] for e in call.expect.fields["events"]]
            self.assertIn("writeConcern", body.absent)
            self.assertIn("readConcern", finish.absent)
            if origin == "none":
                self.assertIn("readConcern", body.absent)
                self.assertIn("writeConcern", finish.absent)
            else:
                self.assertEqual(body.fields["readConcern"], {"level": "local" if origin == "client" else "majority"})
                self.assertEqual(finish.fields["writeConcern"], {"w": 1})
            self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": 1}])
            nested = call.expect.fields["insertReply"]
            check(nested, {"insertedCount": 1, "insertedId": 1}, {})
            with self.assertRaises(Violation):
                check(nested, {"insertedCount": 1, "insertedId": 2}, {})

    def test_reject_callback_relabelled_as_using_client_defaults(self):
        changed = replace(runner.histories()[2], client_defaults=True)
        with self.assertRaisesRegex(ValueError, "runner callback"):
            contract.validate([changed], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "transaction callback options"):
            driver.connection_string(27017, changed, None)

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
