import unittest
from dataclasses import replace

from mongo80 import certificate_users as cert
from mongo80.terms import SameInteger, Violation, check
import contract
import stable_fields


class StrictCertificateTests(unittest.TestCase):
    def test_wire_and_helper_have_distinct_evidence(self):
        raw = list(cert.strict_cases(driver=False))
        clients = list(cert.strict_cases(driver=True))
        for named, plan, client in zip((False, True), raw, clients, strict=True):
            self.assertEqual([s.command for s in plan.steps], ["hello", "authenticate", "find", "hello"])
            self.assertEqual(client.steps[0].request["api"], "mongoc_client_set_server_api")
            for step, call in zip(plan.steps, client.steps[1:], strict=True):
                self.assertEqual(step.command, call.command)
                inline = step.request
                self.assertEqual(stable_fields.admitted(step), ("inline", inline))
                self.assertEqual(call.request["database"], inline["$db"])
                body = {k: v for k, v in inline.items() if k not in ("$db", "apiVersion", "apiStrict")}
                self.assertEqual(body, call.request["command"])
                if step.command == "authenticate":
                    self.assertEqual(body, cert.login(named))
                    self.assertIsNone(stable_fields.admitted(call))
                    self.assertEqual(call.expect.fields["events"][0]["command"], {})
                else:
                    mode, event = stable_fields.admitted(call)
                    self.assertEqual(mode, "client")
                    self.assertEqual(event, {**body, "apiVersion": "1", "apiStrict": True})
                self.assertEqual(call.expect.fields["reply"], step.expect)
            self.assertIsInstance(plan.steps[-1].expect.fields["connectionId"], SameInteger)
            contract.check_certificate_client(client)

    def test_login_rejects_partial_redaction_and_other_registration(self):
        plan, _ = cert.strict_cases(driver=True)
        login = plan.steps[2]
        response = {"events": [{"name": "authenticate", "database": cert.EXTERNAL, "command": {}}],
                    "success": True, "reply": {"ok": 1, "user": cert.SUBJECT, "dbname": cert.EXTERNAL}}
        check(login.expect, response, {})
        response["events"][0]["command"]["apiStrict"] = True
        with self.assertRaises(Violation):
            check(login.expect, response, {})
        changed = replace(login, request={**login.request, "database": "test"})
        with self.assertRaisesRegex(ValueError, "certificate"):
            contract.check_certificate_client(replace(plan, steps=(*plan.steps[:2], changed, *plan.steps[3:])))
