"""The explicit authentication command has a public reply and an empty event body."""

from dataclasses import replace
from pathlib import Path
import unittest

import contract
import driver
from mongo80 import certificate_users as cert, replica
from mongo80.terms import Violation, check


class CertificateCommand(unittest.TestCase):
    def test_leaf_only_then_named_or_inferred_then_logout(self):
        for named in (False, True):
            plan = cert.explicit_login(named)
            self.assertIn(plan, cert.all_clients())
            self.assertEqual(plan.profile, replica.X509)
            uri = driver.connection_string(28200, plan, Path("/private/ca.pem"))
            self.assertIn("tlsCertificateKeyFile=", uri)
            self.assertNotIn("authMechanism=", uri)
            self.assertNotIn(cert.SUBJECT, uri)
            self.assertEqual(len(list(driver.inputs(plan))), 9)
            before, login, status, read, denied, again, logout, after, lost = plan.steps
            self.assertEqual(before, after)
            self.assertEqual(read, again)
            self.assertEqual(status.expect.fields["reply"], cert.authenticated())
            self.assertEqual(logout.request["database"], cert.EXTERNAL)
            self.assertEqual(login.request, {"api": "mongoc_database_command_simple", "database": cert.EXTERNAL,
                                             "command": cert.login(named)})
            self.assertEqual("user" in login.request["command"], named)
            for step in (denied, lost):
                self.assertFalse(step.expect.fields["success"])
                for key in ("reply", "error"):
                    self.assertEqual(step.expect.fields[key].fields["code"], 13)

    def test_no_partial_redaction_or_other_subject(self):
        plan = cert.explicit_login(True)
        login = plan.steps[1]
        event = {"name": "authenticate", "database": cert.EXTERNAL, "command": {}}
        reply = {"ok": 1, "dbname": cert.EXTERNAL, "user": cert.SUBJECT}
        value = {"success": True, "reply": reply, "events": [event]}
        check(login.expect, value, {})
        for extra in ({"events": []}, {"events": [{**event, "command": {"authenticate": 1}}]},
                      {"events": [{**event, "command": {"user": cert.SUBJECT}}]},
                      {"reply": {**reply, "user": "other"}}):
            with self.assertRaises(Violation):
                check(login.expect, {**value, **extra}, {})
        changed = replace(login, request={**login.request, "command": {**cert.login(True), "user": "other"}})
        altered = replace(plan, steps=(plan.steps[0], changed, *plan.steps[2:]))
        with self.assertRaisesRegex(ValueError, "certificate identity"):
            contract.check_certificate_client(altered)
        with self.assertRaisesRegex(ValueError, "certificate identity"):
            list(driver.inputs(altered))
