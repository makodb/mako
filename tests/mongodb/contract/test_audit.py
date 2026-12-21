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

    def test_disjoint_deployments_require_authenticated_profile_for_role_case(self):
        groups = list(run.deployments(run.selected("audit", None)))
        self.assertEqual([profile for profile, _ in groups], ["standalone", "secure", "secure"])
        plan = audit.no_role()
        with self.assertRaisesRegex(ValueError, "audit precondition"):
            contract.validate([replace(plan, profile="standalone")], contract.rulebook())
