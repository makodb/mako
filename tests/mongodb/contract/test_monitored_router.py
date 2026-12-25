"""C router trials are limited to the exact private scope and strict schedules."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import monitored_router as cases, replica
from mongo80.terms import Bind, Ref


class RouterCommands(unittest.TestCase):
    def test_each_rejection_keeps_the_listing_and_sorted_readback(self):
        for strict in (True, False):
            plan = cases.checks(strict=strict)
            self.assertEqual(plan.profile, replica.ROUTER)
            trials = []
            for n, call in enumerate(plan.steps, 1):
                if call.command not in (*cases.TRIALS, cases.CLEAN):
                    continue
                trials.append(call.command)
                status = call.expect.fields
                self.assertIs(status["success"], False)
                event, = status["events"]
                body = event["command"].fields
                self.assertEqual(event["database"], call.request["database"])
                self.assertNotIn("apiVersion", call.request["command"])
                self.assertEqual(call.request["command"], {call.command: body[call.command]})
                error, reply = status["error"].fields["code"], status["reply"].fields["code"]
                if strict:
                    self.assertEqual((body["apiVersion"], body["apiStrict"]), ("1", True))
                    self.assertEqual(event["database"], "admin")
                    self.assertEqual((error, reply), (323, 323))
                    read = plan.steps[n]
                else:
                    self.assertIn("apiVersion", event["command"].absent)
                    self.assertIsInstance(error, Ref)
                    self.assertIsInstance(reply, Bind)
                    self.assertEqual(error.name, reply.name)
                    self.assertEqual(event["database"] == "admin", call.command in ("removeShard", cases.CLEAN))
                    self.assertEqual(plan.steps[n], plan.steps[1])
                    read = plan.steps[n+1]
                self.assertEqual(read.command, "find")
                rows = read.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                self.assertEqual(rows, [{"_id": 1}, {"_id": 2}])
                self.assertTrue(run.independent_tail(plan, n))
            self.assertEqual(tuple(trials), cases.TRIALS if strict else (*cases.TRIALS, cases.CLEAN))

    def test_changing_a_target_or_removing_a_control_invalidates_the_schedule(self):
        for plan in cases.histories():
            index, = (i for i, call in enumerate(plan.steps) if call.command == "removeShard")
            call = plan.steps[index]
            self.assertEqual(call.request["command"], {"removeShard": "missing"})
            other = replace(call, request={**call.request, "command": {"removeShard": "config"}})
            changed = (*plan.steps[:index], other, *plan.steps[index+1:])
            for steps in (changed, plan.steps[:-1]):
                altered = replace(plan, steps=steps)
                self.assertFalse(run.independent_tail(altered, index+1))
                with self.assertRaisesRegex(ValueError, "monitored router schedule"):
                    contract.validate([altered], contract.rulebook(), "client")
