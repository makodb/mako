from dataclasses import replace
import unittest

import contract
import driver
import driver_model
import run
from mongo80 import client_errors as model
from mongo80.terms import Unsupported, Violation, check


class DirectErrorAPI(unittest.TestCase):
    def test_choice_is_single_use_with_invalid_attempts_and_a_query_failure(self):
        plans = run.selected(model.SUITE, None)
        self.assertEqual(plans, model.histories())
        expected = ((), (True,), (True,), (True, False), (True, False), (True, False), (False,),
                    (False, True, False))
        domains = ("query", "query", "server", "query", "server", "server", "query", "server")
        for plan, versions, accepted, domain in zip(plans, model.SCHEDULES, expected, domains, strict=True):
            *assignments, failed, ping = plan.steps
            self.assertEqual([c.request["version"] for c in assignments], list(versions))
            for step, ok in zip(assignments, accepted, strict=True):
                value = {"events": [], "success": ok, "loggedError": not ok}
                check(step.expect, value, {})
                for change in ({"success": not ok}, {"loggedError": ok}, {"events": [{}]}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**value, **change}, {})
            self.assertEqual(failed.request["api"], "mongoc_client_command_with_opts")
            self.assertEqual(failed.command, "listIndexes")
            fields = failed.expect.fields
            check(fields["reply"], {"ok": 0.0, "code": 26, "errmsg": "missing"}, {})
            error = {"domain": domain, "code": 26, "message": "missing"}
            check(fields["error"], error, {})
            for change in ({"code": 27}, {"domain": "query" if domain == "server" else "server"}):
                with self.assertRaises(Violation):
                    check(fields["error"], {**error, **change}, {})
            self.assertEqual(ping.command, "ping")
            self.assertTrue(ping.expect.fields["success"])

    def test_peer_checks_both_versions_and_preserves_documented_conflict(self):
        groups = driver_model.select_suites("error-api")
        self.assertEqual(len(groups["error-api"]), 3)
        for case, plan, replies in groups["error-api"]:
            self.assertTrue(model.selected(plan, allow_peer=True))
            with self.assertRaisesRegex(ValueError, "error API"):
                model.selected(plan)
            self.assertEqual(len(list(driver.inputs(plan))), 2)
            self.assertEqual(len(replies), 1)
            self.assertEqual(replies[0]["ok"], 1)
            self.assertEqual(replies[0]["writeErrors"][0]["code"], 11000)
            choice, insert = plan.steps
            self.assertEqual(choice.request["version"], case.version)
            error = insert.expect.fields["error"]
            domain = "collection" if case.release else "command" if case.version == 1 else "server"
            check(error, {"domain": domain, "code": 11000, "message": "duplicate"}, {})
            for wrong in {"query", "server", "collection", "command"} - {domain}:
                with self.assertRaises(Violation):
                    check(error, {"domain": wrong, "code": 11000, "message": "duplicate"}, {})
            fields = insert.expect.fields["reply"]
            reply = {"insertedCount": 0, "writeErrors": replies[0]["writeErrors"]}
            check(fields, reply, {})
            for change in ({"insertedCount": 1}, {"insertedId": 1}, {"writeErrors": []}):
                with self.assertRaises(Violation):
                    check(fields, {**reply, **change}, {})
            reviews = contract.mandatory_reviews([plan], contract.rulebook())
            self.assertFalse(reviews)
            self.assertEqual(model.LEGACY in case.rules, case.version == 1 and not case.release)

    def test_rejects_unscheduled_settings_and_peer_substitution(self):
        with self.assertRaises(Unsupported):
            model.schedule((True,))
        with self.assertRaises(Unsupported):
            model.Case(0)
        plan = model.schedule((2,))
        bad = replace(plan, steps=plan.steps[:1] + plan.steps)
        for changed in (bad, replace(plan, profile="secure"), replace(plan, name="driver-other")):
            with self.assertRaisesRegex(ValueError, "error API"):
                contract.validate([changed], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "error API"):
                list(driver.inputs(changed))
