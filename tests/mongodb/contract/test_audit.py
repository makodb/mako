from dataclasses import replace
import unittest

import contract
from mongo80 import audit
from mongo80.terms import Violation, check
import run


class AuditTests(unittest.TestCase):
    def test_filter_write_cannot_enable_auditing(self):
        before, write, after = audit.configuration().steps
        self.assertEqual(before, after)
        self.assertIs(write.request["auditAuthorizationSuccess"], False)
        self.assertEqual(write.request["filter"]["atype"]["$in"], ["createCollection", "dropCollection"])
        for step in (before, write, after, audit.no_role().steps[1]):
            check(step.expect, {"ok": 0, "code": 59, "errmsg": "unavailable"}, {})
            for bad in ({"ok": 1}, {"ok": 0}, {"ok": 0, "errmsg": ""}):
                with self.assertRaises(Violation):
                    check(step.expect, bad, {})

    def test_module_and_command_catalogs_are_required_for_community_only_errors(self):
        build, before, read, write, post, after = audit.community().steps
        missing = (read, write, post)
        self.assertEqual(before, after)
        catalog = {"buildInfo": {}, "listCommands": {}}
        check(before.expect, {"ok": 1, "commands": catalog}, {})
        check(build.expect, {"ok": 1, "modules": []}, {})
        for wrong in ({"ok": 1}, {"ok": 1, "modules": ["enterprise"]}):
            with self.assertRaises(Violation):
                check(build.expect, wrong, {})
        for cmd in missing:
            with self.assertRaises(Violation):
                check(before.expect, {"ok": 1, "commands": {**catalog, cmd.command: {}}}, {})
            value = {"ok": 0, "errmsg": "absent", "code": 59, "codeName": "CommandNotFound"}
            check(cmd.expect, value, {})
            for changes in ({"code": 13}, {"codeName": "Unauthorized"}, {"writeConcernError": {}}):
                with self.assertRaises(Violation):
                    check(cmd.expect, {**value, **changes}, {})

    def test_c_rejection_requires_error_and_identity_check(self):
        plan = audit.denied()
        self.assertEqual(plan.steps[-3], plan.steps[-1])
        step = plan.steps[-2]
        self.assertFalse(step.expect.fields["success"])
        self.assertEqual(step.request["command"], audit.MESSAGE)
        cmd = {"name": "logApplicationMessage", "database": "admin", "command": dict(audit.MESSAGE)}
        result = {"success": False, "events": [cmd], "reply": {"ok": 0, "code": 13, "errmsg": "denied"}}
        with self.assertRaises(Violation):
            check(step.expect, result, {})
        check(step.expect, dict(result, error="denied"), {})

    def test_community_calls_require_catalogs_events_and_both_error_codes(self):
        plan = audit.community_client()
        self.assertEqual(plan.profile, "standalone")
        build, before, read, write, post, after = plan.steps
        self.assertEqual(before, after)
        self.assertEqual(build.command, "buildInfo")
        for cmd, wire in zip(plan.steps, audit.community().steps, strict=True):
            self.assertEqual(cmd.request["command"], {k: v for k, v in wire.request.items() if k != "$db"})
            self.assertEqual(cmd.request["database"], "admin")
        for call in (read, write, post):
            event, = call.expect.fields["events"]
            command = call.request["command"]
            reply = {"ok": 0, "code": 59, "errmsg": "missing", "codeName": "CommandNotFound"}
            error = {"domain": "server", "code": 59, "message": "missing"}
            outcome = {"success": False, "error": error, "events": [{**event, "command": command}], "reply": reply}
            check(call.expect, outcome, {})
            for change in ({"events": []}, {"reply": {**reply, "codeName": "Unauthorized"}},
                           {"reply": {**reply, "code": 13}}, {"error": {**error, "code": 13}}):
                with self.assertRaises(Violation):
                    check(call.expect, {**outcome, **change}, {})
        with self.assertRaisesRegex(ValueError, "audit precondition"):
            contract.validate([replace(plan, steps=plan.steps[1:])], contract.rulebook(), "client")

    def test_disjoint_deployments_require_authenticated_profile_for_role_case(self):
        groups = list(run.deployments(run.selected("audit", None)))
        self.assertEqual([profile for profile, _ in groups], ["standalone", "secure", "secure"])
        plan = audit.no_role()
        with self.assertRaisesRegex(ValueError, "audit precondition"):
            contract.validate([replace(plan, profile="standalone")], contract.rulebook())
