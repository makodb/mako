from dataclasses import replace
import unittest

import contract
from mongo80 import client_settings as settings
from mongo80.terms import Unsupported, Violation, check


class SettingTests(unittest.TestCase):
    def test_unset_and_explicit_false_are_distinct(self):
        plan = settings.optional()
        observed = [(s.request["settingsSlot"], s.expect.fields["value"])
                    for s in plan.steps if s.request["api"] == "mongoc_optional_is_set"]
        self.assertEqual(observed, [(0, False), (1, False), (0, True), (0, True), (1, True), (0, False), (1, True)])
        for step in plan.steps:
            self.assertEqual(step.expect.fields["events"], [])
        with self.assertRaises(Unsupported):
            settings.local("optional_init", "option_value", slot=True)

    def test_invalid_version_must_preserve_the_output_value(self):
        plan = settings.versions()
        for step in plan.steps:
            if step.request.get("text") in (None, "1"):
                continue
            expected = {"success": False, "events": [], "unchanged": True, "isV1": False}
            check(step.expect, expected, {})
            for mutation in ({"success": True}, {"unchanged": False}, {"isV1": True}, {"events": [{}]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**expected, **mutation}, {})

    def test_installed_copy_survives_changes_and_release_before_commands(self):
        plan = settings.declaration()
        releases = [s.request["settingsSlot"] for s in plan.steps if s.request["api"] == "mongoc_server_api_destroy"]
        self.assertEqual(releases, [0, 1])
        self.assertEqual(plan.steps[-3].request["api"], "mongoc_server_api_destroy")
        self.assertEqual([s.command for s in plan.steps[-2:]], ["insert", "find"])
        for step in plan.steps[-2:]:
            event, = step.expect.fields["events"]
            cmd = event["command"]
            self.assertIs(cmd.fields["apiStrict"], False)
            self.assertIs(cmd.fields["apiDeprecationErrors"], True)
            check(cmd, cmd.fields, {})
            for bad in ({**cmd.fields, "apiStrict": True},
                        {**cmd.fields, "apiDeprecationErrors": False},
                        {k: v for k, v in cmd.fields.items() if k != "apiStrict"}):
                with self.assertRaises(Violation):
                    check(cmd, bad, {})

    def test_lifetime_edits_invalidate_a_plan_before_execution(self):
        plan = settings.declaration()
        for steps in (plan.steps[1:], plan.steps[:-3] + plan.steps[-2:], tuple(reversed(plan.steps))):
            with self.assertRaisesRegex(ValueError, "settings lifetime"):
                contract.validate([replace(plan, steps=steps)], contract.rulebook(), "client")
