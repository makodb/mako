from dataclasses import replace
import unittest

import contract
import driver_model
from mongo80 import client_owners as owners
from mongo80.terms import Unsupported, Violation, check


class SettingsOwnerTests(unittest.TestCase):
    def test_uri_chain_never_uses_an_application_command_or_an_external_address(self):
        plan = owners.lifetime()
        self.assertIn(plan, driver_model.local_plans())
        uris = [s for s in plan.steps if s.request["api"] == "mongoc_uri_set_database"]
        self.assertEqual([s.expect.fields["success"] for s in uris], [True, False, True])
        self.assertIn(".", uris[1].request["name"])
        for step in plan.steps:
            self.assertFalse({"uri", "host", "port", "password"}.intersection(step.request))
            self.assertEqual(step.expect.fields["events"], [])
        defaults = [s.expect.fields["found"] for s in plan.steps
                    if s.request["api"] == "mongoc_client_get_default_database"]
        self.assertEqual(defaults, [False, True])

    def test_owners_and_copies_cannot_be_substituted(self):
        for owner in owners.OWNERS:
            plan = owners.commands(owner)
            self.assertNotIn(plan, driver_model.local_plans())
            commands = [step for step in plan.steps if step.command]
            self.assertEqual(len(commands), 10)
            for step in commands:
                self.assertEqual(step.request["settingsSlot"], int(owner != "client"))
                self.assertTrue(step.request["api"].startswith("mongoc_" + owner + "_"))
            call = commands[0]
            altered = replace(call, request={**call.request, "settingsSlot": 1 - call.request["settingsSlot"]})
            steps = tuple(altered if s is call else s for s in plan.steps)
            with self.assertRaisesRegex(ValueError, "invalid settings lifetime"):
                contract.validate([replace(plan, steps=steps)], contract.rulebook(), "client")
        with self.assertRaises(Unsupported):
            owners.commands("uri")

    def test_concern_overrides_are_independent_and_scoped_to_one_command(self):
        for owner in owners.OWNERS:
            plan = owners.commands(owner)
            actual = []
            for step in plan.steps:
                if step.command is None:
                    continue
                event, = step.expect.fields["events"]
                expected = event["command"]
                fields = expected.fields
                check(expected, fields, {})
                actual.append((fields.get("readConcern", {}).get("level"), fields.get("writeConcern", {}).get("w")))
                for key in ("readConcern", "writeConcern"):
                    wrong = dict(fields)
                    if key in wrong:
                        del wrong[key]
                    else:
                        wrong[key] = {}
                    with self.assertRaises(Violation):
                        check(expected, wrong, {})
            self.assertEqual(actual, [(None, 1), (None, "majority"), ("local", None), ("majority", None),
                                      ("local", 1), ("local", None), ("majority", 1), ("local", None),
                                      ("local", "majority"), ("local", None)])
