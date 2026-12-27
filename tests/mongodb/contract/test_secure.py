from dataclasses import replace
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import bsoncodec
import contract
import driver
from mongo80 import secure
from mongo80.terms import Violation, check
import run
import transport


class SecureTests(unittest.TestCase):
    def setUp(self):
        self.plan, = secure.clients()

    def test_private_tls_chain_and_key_lifetime(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "transport"
            authority, server = transport.issue(path)
            self.assertEqual(set(path.iterdir()), {authority, server})
            self.assertFalse(path.stat().st_mode & 0o077)
            self.assertFalse(server.stat().st_mode & 0o077)
            self.assertNotIn(b"PRIVATE KEY", authority.read_bytes())
            for flag, value in (("-verify_ip", "127.0.0.1"), ("-verify_hostname", "localhost")):
                subprocess.run(["openssl", "verify", "-CAfile", authority, "-purpose", "sslserver",
                                flag, value, server], check=True, timeout=5, capture_output=True)

    def test_encrypted_processes_and_trust_are_required(self):
        plans = contract.compile_plans("secure")
        self.assertEqual(list(run.deployments(plans)), [("secure", [p]) for p in plans])
        with self.assertRaisesRegex(ValueError, "TLS configuration"):
            driver.invoke(None, 1234, self.plan)
        with self.assertRaisesRegex(ValueError, "TLS configuration"):
            driver.invoke(None, 1234, replace(self.plan, profile="standalone"), trust="example")
        raw = secure.handshake()
        with self.assertRaisesRegex(ValueError, "TLS connection"):
            contract.validate([replace(raw, steps=(replace(raw.steps[0], reopen_before=True),))],
                              contract.rulebook())

    def test_input_pipe_only_and_only_for_registered_accounts(self):
        names = iter(["offline-admin", "offline-writer", "offline-reader"])

        def prepare(doc):
            return bsoncodec.prepare_request(doc, generate=lambda _: next(names))

        with patch.object(driver, "bsoncodec", wraps=bsoncodec) as codec, patch.object(
                driver.subprocess, "run", return_value=Mock(returncode=2, stderr=b"offline-admin")) as command:
            codec.prepare_request.side_effect = prepare
            with self.assertRaisesRegex(ValueError, "^account adapter exited 2$"):
                driver.invoke("driver", 1234, self.plan, trust=Path("/a b/ca.pem"))
        args, = command.call_args.args
        self.assertEqual(len(args), 2)
        self.assertIn("tls=true&tlsCAFile=%2Fa%20b%2Fca.pem", args[1])
        self.assertNotIn("offline-", repr(args))
        self.assertNotIn("offline-", repr(self.plan))
        data = bsoncodec.Reader(command.call_args.kwargs["input"])
        logins = [data.document() for _ in self.plan.steps]
        for row in logins:
            if row["api"] == secure.OPEN:
                expected = "admin" if row["username"] == secure.ADMIN else row["username"]
                self.assertEqual(row["password"], "offline-" + expected)
        login = self.plan.steps[1]
        unbound = replace(self.plan, steps=(login,))
        with self.assertRaisesRegex(ValueError, "unregistered"):
            list(driver.inputs(unbound))
        for overrides in ({"authSource": "other"}, {"password": "offline"}, {"authMechanism": "other"}):
            step = replace(login, request={**login.request, **overrides})
            invalid = replace(self.plan, steps=(self.plan.steps[0], step))
            with self.assertRaisesRegex(ValueError, "unregistered"):
                contract.validate([invalid], contract.rulebook(), "client")

    def test_connection_roles_and_access_are_scoped(self):
        identities = []
        for call in self.plan.steps:
            if call.command == "connectionStatus":
                identities.append(call.expect.fields["reply"].fields["authInfo"].fields)
        readers = [info for info in identities if info["authenticatedUsers"][0]["user"] == "reader"]
        self.assertEqual([i["authenticatedUserPrivileges"].grants for i in readers],
                         [(("reports", "find"),), (("reports", "find"), ("reports", "insert")),
                          (("reports", "find"),)])
        self.assertEqual([s.command for s in self.plan.steps if "client.secure_deny" in s.rules],
                         ["find", "insert", "insert"])
        self.assertEqual([s.expect.fields["success"] for s in self.plan.steps if s.command == "insert"],
                         [True, False, True, False])

    def test_denied_writes_preserve_state_and_require_unauthorized(self):
        denied = [s for s in self.plan.steps if "client.secure_deny" in s.rules]
        for call in denied:
            result = call.expect.fields["reply"]
            check(result, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
            for response in ({"ok": 1}, {"ok": 0, "code": 18, "errmsg": "other"}):
                with self.assertRaises(Violation):
                    check(result, response, {})
        batches = [s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                   for s in self.plan.steps if s.command == "find" and s.expect.fields["success"]]
        self.assertEqual([len(b) for b in batches], [1, 1, 1, 2, 2])
        self.assertEqual(batches[-1], batches[-2])

    def test_failures_only_publish_step_context(self):
        history = {"failures": [], "passedSteps": 0, "passedHistories": 0}
        with patch.object(driver, "invoke", side_effect=ValueError("offline-example")), patch("builtins.print") as log:
            run.execute("memory", [self.plan], Mock(profile="secure"), history, None)
        self.assertEqual(len(history["failures"]), 1)
        self.assertNotIn("offline-example", repr(history))
        self.assertNotIn("offline-example", repr(log.call_args_list))
