from dataclasses import replace
from pathlib import Path
import subprocess
import tempfile
import unittest

import bsoncodec
import contract
import driver
from mongo80 import certificate_users as cert, replica
from mongo80.terms import Violation, check
import run
import transport


class CertificateUserTests(unittest.TestCase):
    def test_leaf_profile_and_published_subject_format(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "transport"
            ca, server = transport.issue(directory, client=True)
            leaf = directory / "client.pem"
            self.assertEqual(set(directory.iterdir()), {ca, server, leaf})
            self.assertFalse(leaf.stat().st_mode & 0o077)
            result = subprocess.check_output(["openssl", "x509", "-in", leaf, "-noout", "-subject",
                                              "-nameopt", "RFC2253"], timeout=5, text=True)
            self.assertEqual(result.partition("=")[2].strip(), cert.SUBJECT)
            verify = ["openssl", "verify", "-CAfile", ca, "-purpose"]
            for purpose, accepts in (("sslclient", True), ("sslserver", False)):
                code = subprocess.run([*verify, purpose, leaf], timeout=5, capture_output=True).returncode
                self.assertEqual(code == 0, accepts)

    def test_external_logins_never_take_passwords(self):
        setup, inferred, named = cert.clients()
        self.assertEqual(setup.steps[-1].request["database"], cert.EXTERNAL)
        self.assertNotIn("pwd", setup.steps[-1].request["command"])
        self.assertEqual(setup.steps[-1].expect.fields["events"][0]["command"], {})
        trust = Path("/a b/ca.pem")
        self.assertNotIn("tlsCertificateKeyFile", driver.connection_string(2345, setup, trust))
        for plan, explicit in ((inferred, False), (named, True)):
            options = driver.connection_string(2345, plan, trust)
            self.assertIn("tlsCertificateKeyFile=%2Fa%20b%2Fclient.pem", options)
            self.assertNotIn(cert.SUBJECT, options)
            req = bsoncodec.decode(next(driver.inputs(plan)))
            self.assertNotIn("password", req)
            self.assertEqual("username" in req, explicit)
            self.assertEqual(req["authMechanism"], cert.MECHANISM)
            self.assertEqual(req["authSource"], cert.EXTERNAL)
            first = plan.steps[0]
            for changed in ({"password": "forbidden"}, {"username": "another"}, {"authSource": "admin"}):
                invalid = replace(first, request={**first.request, **changed})
                bad = replace(plan, steps=(invalid, *plan.steps[1:]))
                with self.assertRaisesRegex(ValueError, "certificate"):
                    contract.validate([bad], contract.rulebook(), "client")
                with self.assertRaisesRegex(ValueError, "certificate"):
                    list(driver.inputs(bad))

    def test_raw_and_driver_schedules_require_registration_first(self):
        wire = list(cert.histories())
        with self.assertRaisesRegex(ValueError, "registration"):
            list(run.deployments(wire))
        for case in [None, *[p.name for p in contract.compile_plans("x509")]]:
            [(profile, group)] = list(run.deployments(run.selected("x509", case)))
            self.assertEqual(profile, replica.X509)
            self.assertEqual(group[0], cert.registration())
            self.assertEqual(len(group), 6 if case is None else 1 if case == cert.SETUP else 2)
        for plan, explicit in zip(wire[:2], (False, True), strict=True):
            identity = plan.steps[1]
            self.assertEqual("user" in identity.request, explicit)
            self.assertNotIn("pwd", identity.request)
            self.assertEqual(identity.request["$db"], cert.EXTERNAL)
            for change in ({"user": "other"}, {"dbname": "admin"}):
                with self.assertRaises(Violation):
                    check(identity.expect, {"ok": 1, "dbname": cert.EXTERNAL, "user": cert.SUBJECT, **change}, {})
            self.assertEqual(plan.steps[0].expect, plan.steps[-2].expect)
        first, absent, last = wire[-1].steps
        self.assertEqual(first, last)
        with self.assertRaises(Violation):
            check(absent.expect, {"ok": 1}, {})
