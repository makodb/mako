from dataclasses import replace
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import bsoncodec
import contract
import driver
from mongo80 import certificate_users as cert, replica
from mongo80.terms import Violation, check
import run
import transport


class CertificateUserTests(unittest.TestCase):
    def test_alternate_inputs_count_only_the_two_string_mismatches(self):
        import ledger
        plan = cert.field_types()
        _, wrong, still, other, anonymous, control, *_ = plan.steps
        self.assertEqual(still, anonymous)
        self.assertEqual(control.request, {**cert.login(True), "$db": cert.EXTERNAL})
        totals, fields = ledger.options([plan])
        slots = fields["authenticate"]["syntax"]["alternate"]
        self.assertEqual(totals["alternateInvalidOccurrences"], 2)
        self.assertEqual([(v["path"], v.get("invalidOccurrences", 0), v["positiveRuleUses"]) for v in slots],
                         [("authenticate", 0, 1), ("mechanism", 1, 1), ("user", 1, 1)])
        for bad in (wrong, other):
            self.assertEqual([k for k, v in bad.request.items() if v != control.request[k]], [bad.invalid_type])
            for changed in (replace(bad, invalid_type=None), replace(bad, expect=control.expect),
                            replace(bad, request={**control.request, bad.invalid_type: "different"})):
                with self.assertRaises(ValueError):
                    ledger.options([replace(plan, steps=(changed,))])

    def test_first_command_and_effective_role_on_the_same_connection(self):
        for named in (False, True):
            greeting, status, *rest = cert.speculative(named).steps
            self.assertEqual(greeting.request["speculativeAuthenticate"], cert.login(named))
            self.assertNotIn("authenticate", [step.command for step in rest])
            with self.assertRaises(Violation):
                check(greeting.expect, {"ok": 1., "isWritablePrimary": True}, {})
            grants = status.expect.fields["authInfo"].fields["authenticatedUserPrivileges"]
            allowed = {"resource": {"db": cert.DATABASE, "collection": ""}, "actions": ["find"]}
            check(grants, [allowed], {})
            for invalid in ([{**allowed, "actions": ["listCollections"]}],
                            [allowed, {**allowed, "resource": {"cluster": True}}],
                            [{**allowed, "resource": {"db": "other", "collection": ""}}], []):
                with self.assertRaises(Violation):
                    check(grants, invalid, {})

    def test_settings_start_without_client_leaf_and_with_unrelated_trust(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            transport.arguments(root, client=True)
            directory = root / "transport"
            trust = directory / "ca.pem"
            other = directory / "other" / "ca.pem"
            for ca, succeeds in ((trust, True), (other, False)):
                command = ["openssl", "verify", "-CAfile", ca, "-purpose", "sslserver", directory / "server.pem"]
                result = subprocess.run(command, capture_output=True, timeout=5)
                self.assertEqual(result.returncode == 0, succeeds)
            for plan in cert.settings():
                uri = driver.connection_string(2345, plan, trust)
                self.assertIn("tls=true&tlsCAFile=", uri)
                self.assertTrue(uri.endswith("%2Fother%2Fca.pem"))
                self.assertNotIn("tlsCertificateKeyFile", uri)
                self.assertNotIn("username", uri)
                batch = [bsoncodec.decode(s) for s in driver.inputs(plan)]
                self.assertTrue(all("password" not in s for s in batch))
                self.assertEqual(batch[0]["authMechanism"], cert.MECHANISM)
                self.assertEqual("username" in batch[0], plan.name.endswith("_named"))
                self.assertEqual([s.command for s in plan.steps if s.command],
                                 ["connectionStatus", "find", "insert", "find"])
                index = 2 if plan.pooled else 1
                prefix = "mongoc_client_pool_" if plan.pooled else "mongoc_client_"
                self.assertEqual(batch[index], {"api": prefix + "set_ssl_opts"})
                if plan.pooled:
                    self.assertIn(batch[index + 1]["api"], {prefix + "pop", prefix + "try_pop"})
                    self.assertEqual([s["api"] for s in batch[-2:]], [prefix + "push", prefix + "destroy"])
                with patch("driver.subprocess.run") as start:
                    start.return_value.returncode = 2
                    with self.assertRaisesRegex(ValueError, "account adapter"):
                        driver.invoke("driver", 2345, plan, trust=trust)
                    args, = start.call_args.args
                    self.assertEqual(args[-1], "--x509-pool" if plan.pooled else "--x509-client")
                    self.assertEqual(start.call_args.kwargs["cwd"], directory.resolve())

    def test_settings_reject_altered_inputs_before_start(self):
        plan = cert.configured(True, "pop")
        setter = plan.steps[2]
        changed = replace(setter, request={**setter.request, "pem_file": "other"})
        invalid = (replace(plan, pooled=1), replace(plan, profile=replica.SECURE),
                   replace(plan, steps=(*plan.steps[:2], changed, *plan.steps[3:])),
                   replace(plan, steps=(*plan.steps[:2], plan.steps[3], setter, *plan.steps[4:])))
        for case in invalid:
            with self.assertRaises(ValueError):
                contract.validate([case], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "certificate"):
                list(driver.inputs(case))
            with self.assertRaisesRegex(ValueError, "certificate"):
                driver.connection_string(2345, case, Path("ca.pem"))
        for port, path in ((True, "ca.pem"), ("2345", "ca.pem"), (2345, None), (2345, "other")):
            with self.assertRaisesRegex(ValueError, "certificate"):
                driver.connection_string(port, plan, path)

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
        names = [p.name for p in contract.compile_plans("x509")]
        self.assertIn(cert.field_types().name, names)
        for case in [None, *names]:
            [(profile, group)] = list(run.deployments(run.selected("x509", case)))
            self.assertEqual(profile, replica.X509)
            self.assertEqual(group[0], cert.registration())
            expected = names if case is None else [cert.SETUP] if case == cert.SETUP else [cert.SETUP, case]
            self.assertCountEqual([plan.name for plan in group], expected)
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


class CertificateResourceTests(unittest.TestCase):
    def test_pairs_have_disjoint_accounts_and_bootstraps(self):
        plans = run.selected(cert.SCOPE_SUITE, None)
        self.assertEqual(len(plans), 12)
        pairs = list(run.deployments(plans))
        self.assertEqual(len(pairs), 6)
        for scope, (profile, (setup, case)) in zip(cert.SCOPES, pairs, strict=True):
            self.assertEqual(profile, replica.X509)
            self.assertEqual(setup, cert.registration(scope))
            self.assertEqual(case, cert.scoped_history(scope))
            self.assertEqual(run.selected(cert.SCOPE_SUITE, case.name), [setup, case])
            self.assertEqual(run.selected(cert.SCOPE_SUITE, setup.name), [setup])
            self.assertNotIn("tlsCertificateKeyFile", driver.connection_string(2345, setup, Path("/ca.pem")))
            create, external = [bsoncodec.decode(item)["command"] for item in list(driver.inputs(setup))[-2:]]
            self.assertNotIn("pwd", external)
            self.assertEqual(create["createRole"], external["roles"][0]["role"])
            self.assertEqual(create["roles"], [])
            self.assertEqual(create["privileges"], [cert.privilege(scope)])
            self.assertEqual(external["roles"], [cert.scoped_role(scope)])
            self.assertEqual(setup.steps[-1].expect.fields["events"][0]["command"], {})
            with self.assertRaisesRegex(ValueError, "registration"):
                list(run.deployments([cert.registration(), case]))

    def test_reported_grant_does_not_rely_on_client_summary(self):
        for scope in cert.SCOPES:
            steps = cert.scoped_history(scope).steps
            inspect = steps[3]
            self.assertEqual(steps[12], inspect)
            self.assertTrue(inspect.request["showPrivileges"])
            grant = cert.privilege(scope)
            resource = {k: v for k, v in grant["resource"].items() if k != "db" or v}
            row = {"actions": grant["actions"], "resource": resource}
            info = {"authenticatedUsers": [{"db": cert.EXTERNAL, "user": cert.SUBJECT}],
                    "authenticatedUserRoles": [cert.scoped_role(scope)]}
            check(steps[2].expect, {"ok": 1, "authInfo": info}, {})
            for grants in ([row], [], [row, row], [dict(row, actions=["insert"])],
                           [dict(row, resource=dict(resource, db="other"))]):
                reply = {"ok": 1, "authInfo": dict(info, authenticatedUserPrivileges=grants)}
                if grants == [row]:
                    check(inspect.expect, reply, {})
                    with self.assertRaises(Violation):
                        check(steps[2].expect, reply, {})
                else:
                    with self.assertRaises(Violation):
                        check(inspect.expect, reply, {})

    def test_action_matrix_checks_cross_database_and_sibling_names(self):
        expected = {
            "cluster": "1000000", "any": "0111111", "bucket_db": "0011000",
            "bucket_all": "0011011", "bucket_collection": "0010010", "bucket_exact": "0010000",
        }
        self.assertEqual(set(expected), set(cert.SCOPES))
        for scope, bits in expected.items():
            steps = cert.scoped_history(scope).steps
            commands = [s for s in steps if "x509.access" in s.rules]
            self.assertEqual([s.command for s in commands[:8]], ["serverStatus", *(["find"] * 6), "insert"])
            self.assertEqual(commands[-1].command, "serverStatus" if scope == "cluster" else "find")
            for bit, op in zip(bits + "00", commands, strict=True):
                error = {"ok": 0, "code": 13, "errmsg": "unauthorized"}
                if bit == "0":
                    check(op.expect, error, {})
                    with self.assertRaises(Violation):
                        check(op.expect, {**error, "code": 26}, {})
                else:
                    with self.assertRaises(Violation):
                        check(op.expect, error, {})

    def test_grants_are_compared_at_bson_type_precision(self):
        plan = cert.registration("cluster")
        create = plan.steps[-2]
        command = {**create.request["command"], "privileges": [
            {"resource": {"cluster": 1}, "actions": ["serverStatus"]}]}
        step = replace(create, request={**create.request, "command": command})
        wrong = replace(plan, steps=(*plan.steps[:-2], step, plan.steps[-1]))
        self.assertEqual(plan, wrong)
        with self.assertRaisesRegex(ValueError, "certificate"):
            contract.validate([wrong], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "certificate"):
            list(driver.inputs(wrong))
        with self.assertRaisesRegex(ValueError, "registration"):
            list(run.deployments([wrong]))
