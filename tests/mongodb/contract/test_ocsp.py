"""Certificate status is a fixture input. Check the observed failure cause separately."""

from collections import Counter
from copy import deepcopy
from dataclasses import replace
from pathlib import Path
import unittest
from unittest.mock import patch

import contract
import driver
import ocsp_fixture
import ocsp_target
import run
from mongo80 import ocsp_prose as model, uri_constraints
from mongo80.terms import Violation, check


class CertificateStatus(unittest.TestCase):
    def test_linux_matrix_is_exhaustive_and_isolated(self):
        histories = model.histories()
        groups = list(run.deployments(histories))
        self.assertEqual(len(histories), 72)
        self.assertEqual(len({p.name for p in histories}), 72)
        self.assertEqual(len(groups), 72)
        self.assertTrue(all(len(group) == 1 and group[0].profile == profile for profile, group in groups))
        cases = Counter()
        for p in histories:
            call, = p.steps
            fixture = call.request["ocspFixture"]
            uri = driver.connection_string(27018, p, Path("/private/transport/ca.pem"))
            self.assertTrue(uri.startswith("mongodb://127.0.0.1:27018/"))
            for mode in model.MODES[1:]:
                self.assertEqual("&" + mode + "=true" in uri, fixture["mode"] == mode)
            cases[fixture["algorithm"], fixture["mode"], call.expect.fields["success"]] += 1
        for algorithm in model.ALGORITHMS:
            self.assertEqual(cases[algorithm, "default", True], 5)
            self.assertEqual(cases[algorithm, "default", False], 7)
            for mode in model.MODES[1:]:
                self.assertEqual(cases[algorithm, mode, True], 12)
        self.assertTrue(contract.public_programs(contract.rulebook(), "driver-helpers", contract.helper_programs()))

    def test_wrong_diagnostic_or_unavailable_witness_fails(self):
        cases = {p.name: p.steps[0] for p in model.histories()}
        for name, status, served, revoked in (
                ("revoked_staple_rsa_delegate", "revoked", False, True),
                ("revoked_online_ecdsa_issuer", None, True, True),
                ("required_revoked_rsa_issuer", None, False, False),
                ("required_unavailable_ecdsa_none", None, False, False)):
            call = cases["ocsp_" + name + "_default"]
            error = {"selectionFailure": True, "revoked": revoked, "requiredStaple": not revoked, "message": "error"}
            observed = {"success": False, "events": [], "error": error, "stapledStatus": status, "statusServed": served}
            check(call.expect, observed, {})
            for bad in ({"statusServed": not served}, {"stapledStatus": None if status else "revoked"},
                        {"events": [{"name": "ping"}]}, {"error": {**error, "selectionFailure": False}},
                        {"error": {**error, "revoked": not revoked, "requiredStaple": revoked}}):
                with self.assertRaises(Violation):
                    check(call.expect, {**observed, **bad}, {})

    def test_ordinary_unavailable_and_mandatory_staple_have_different_results(self):
        calls = {p.name: p.steps[0] for p in model.histories()}
        success = {"success": True, "events": [{"name": "ping", "database": "admin", "command": {"ping": 1}}],
                   "reply": {"ok": 1}, "stapledStatus": None, "statusServed": False}
        check(calls["ocsp_unavailable_rsa_none_default"].expect, success, {})
        with self.assertRaises(Violation):
            check(calls["ocsp_required_unavailable_rsa_none_default"].expect, success, {})
        with self.assertRaises(Violation):
            check(calls["ocsp_good_online_rsa_issuer_default"].expect, success, {})

    def test_only_the_named_local_fixture_is_admitted(self):
        plan = model.histories()[0]
        req = deepcopy(plan.steps[0].request)
        req["ocspFixture"]["mode"] = "external"
        changed = replace(plan, steps=(replace(plan.steps[0], request=req),))
        with self.assertRaises(ValueError):
            driver.connection_string(27018, changed, Path("/private/transport/ca.pem"))
        with self.assertRaises(ValueError):
            driver.connection_string(27018, plan, None)
        with self.assertRaises(ValueError):
            list(run.deployments([changed]))
        for bad in ([changed], [plan, plan], []):
            with self.assertRaises(ValueError), ocsp_target.deployment("mongodb", None, None, bad):
                self.fail("unreviewed fixture started")

    def test_probe_needs_the_right_serial_and_status(self):
        lines = b"OCSP Response Status: successful (0x0)\n  Serial Number: 01a2\n Cert Status: good\n"
        with patch("ocsp_fixture.subprocess.run") as command:
            command.return_value.stdout = lines
            self.assertEqual(ocsp_fixture.probe(None, 27018, 0x1a2), "good")
            for output in (b"", lines.replace(b"01a2", b"abab"), lines.replace(b"good", b"unknown")):
                command.return_value.stdout = output
                with self.assertRaises(Violation):
                    ocsp_fixture.probe(None, 27018, 0x1a2)
            command.return_value.stdout = b"OCSP response: no response sent\n"
            self.assertIsNone(ocsp_fixture.probe(None, 27018, 0x1a2))

    def test_option_conflicts_link_to_the_private_uri_suite(self):
        calls = [p.steps[0] for p in uri_constraints.flags() if "client.uri_flag_conflict" in p.steps[0].rules]
        for owner in ("tlsinsecure", "tlsallowinvalidcertificates"):
            for opt in ("tlsdisablecertificaterevocationcheck", "tlsdisableocspendpointcheck"):
                matched = [s for s in calls if owner + "=true" in s.request["uri"].lower()
                           and opt + "=false" in s.request["uri"].lower()]
                self.assertEqual(len(matched), 2)
                self.assertTrue(all(s.expect.fields["invalidArgument"] for s in matched))
