from dataclasses import replace
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import certificate_target
import contract
import matrix
import run
import transport
from mongo80 import certificates as certs, replica
from mongo80.terms import Violation, check


class CertificateTests(unittest.TestCase):
    def test_status_is_closed_and_requires_error_detail(self):
        for success in (False, True):
            reply = certs.status(success)
            self.assertEqual(matrix.outcome(reply), "ok" if success else "error")
            extra = {} if success else {"errmsg": "unavailable"}
            for value in (success, int(success), float(success)):
                check(reply, {"ok": value, **extra}, {})
            for value in (not success, 2, -1, 0.5, "true", None):
                with self.assertRaises(Violation):
                    check(reply, {"ok": value, **extra}, {})
        for invalid in ({"ok": 0}, {"ok": False, "errmsg": ""}):
            with self.assertRaises(Violation):
                check(certs.status(False), invalid, {})

    def test_every_handshake_selects_the_right_issued_leaf(self):
        old, new = b"issued-A", b"issued-B"
        for plan in certs.histories():
            for step in plan.steps:
                if step.command != "hello":
                    continue
                fresh = step == plan.steps[-1]
                certs.peer(step, new if fresh else old, old, new)
                with self.assertRaises(Violation):
                    certs.peer(step, old if fresh else new, old, new)
                with self.assertRaises(Violation):
                    certs.peer(step, old, old, old)

    def test_missing_and_invalid_keep_old_and_then_repair(self):
        for case in ("missing", "invalid"):
            initial, bad, held, probe, repair, again, fresh = certs.schedule(case).steps
            self.assertIn("cert." + case, bad.rules)
            self.assertIn("cert.reload", repair.rules)
            self.assertEqual(held, again)
            self.assertIn("cert.retain", probe.rules)
            for step in initial, held:
                self.assertFalse(certs.new_connection(step))
            for step in probe, fresh:
                self.assertTrue(certs.new_connection(step))

    def test_no_stale_or_replaced_log(self):
        step = certs.schedule("message").steps[1]
        marker = certs.MESSAGE.encode()
        certs.logged(step, b"start", b"start" + marker)
        for before, after in ((marker, marker + b"other"), (b"start", marker)):
            with self.assertRaises(Violation):
                certs.logged(step, before, after)

    def test_private_certificates_and_rotation_are_confined(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            args = transport.arguments(root, replacement=True)
            self.assertIn("--noauth", args)
            self.assertIn("requireTLS", args)
            self.assertNotIn("--auth", args)
            path = root / "transport"
            self.assertEqual({p.name for p in path.iterdir()},
                             {"ca.pem", "server.pem", "next.pem", "server.der", "next.der"})
            for name in ("server", "next"):
                pem = path / (name + ".pem")
                self.assertEqual(pem.stat().st_mode & 0o077, 0)
                subprocess.run(["openssl", "verify", "-CAfile", path / "ca.pem", "-purpose", "sslserver",
                                "-verify_ip", "127.0.0.1", pem], check=True, timeout=5, capture_output=True)
                der = subprocess.run(["openssl", "x509", "-in", pem, "-outform", "DER"],
                                     check=True, timeout=5, capture_output=True)
                self.assertEqual(der.stdout, (path / (name + ".der")).read_bytes())
            self.assertNotEqual((path / "server.der").read_bytes(), (path / "next.der").read_bytes())
            target = Mock(profile="secure", data=root)
            missing = certs.schedule("missing").steps[1]
            with self.assertRaises(ValueError):
                certificate_target.perform(target, None, 1, missing, {})
            self.assertTrue((path / "server.pem").exists())
            target.profile = replica.CERTS
            with patch("certificate_target.wire.exchange"):
                certificate_target.perform(target, None, 1, missing, {})
                self.assertFalse((path / "server.pem").exists())
                certificate_target.perform(target, None, 2, certs.schedule("replace").steps[1], {})
                self.assertTrue((path / "server.pem").exists())
                self.assertFalse((path / "next.pem").exists())
        with self.assertRaises(ValueError):
            transport.arguments(None, replacement=True, member_key=True)

    def test_no_account_bootstrap_on_the_file_only_listener(self):
        groups = list(run.deployments(run.selected("certificates", None)))
        self.assertEqual(len(groups), 5)
        for profile, group in groups:
            self.assertEqual(len(group), 1)
            self.assertEqual(profile == "secure", group[0] == certs.permissions())
        with self.assertRaisesRegex(ValueError, "private certificate"):
            contract.validate([replace(certs.permissions(), profile=replica.CERTS)], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "private certificate"):
            contract.validate([replace(certs.schedule("missing"), profile="standalone")], contract.rulebook())

    def test_cluster_permissions_and_rejection_code(self):
        commands = [step for step in certs.permissions().steps if step.command == certs.COMMAND]
        self.assertEqual([step.expect.fields["success"] for step in commands], [False, True])
        with self.assertRaises(Violation):
            check(commands[0].expect.fields["reply"], {"ok": 0, "code": 1, "errmsg": "not authorized"}, {})
