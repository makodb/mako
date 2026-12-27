import unittest
from pathlib import Path
from threading import Barrier, current_thread
from unittest.mock import patch

import run
import socks_target
import sources
from mongo80 import replica, socks_prose as model
from mongo80.terms import Unsupported, Violation, check


class SocksCases(unittest.TestCase):
    def test_table_and_repeated_inputs(self):
        rows = sources.rows("socks_prose")
        self.assertEqual([row["line"] for row in rows], list(range(31, 42)))
        self.assertEqual([row["row"] for row in rows], list(range(1, 12)))
        self.assertEqual(len(rows), len(model.TABLE))
        self.assertCountEqual([name for row in rows for name in row["histories"]],
                              [p.name for p in model.histories()])
        for row in rows:
            direct, protected, kind = model.TABLE[row["row"] - 1]
            self.assertEqual((row["direct"], row["protected"], row["credential"]), (direct, protected, kind))
            self.assertEqual(len(row["histories"]), 5 if row["row"] in (2, 8) else 4)
        for left, right in ((2, 9), (4, 11)):
            self.assertEqual(model.TABLE[left - 1], model.TABLE[right - 1])
            self.assertNotEqual(rows[left - 1]["histories"], rows[right - 1]["histories"])

    def test_tls_and_option_forms_have_identical_outcomes(self):
        for row in range(1, 12):
            cases = [model.program(row, form, tls) for form in model.FORMS for tls in (True, False)]
            self.assertEqual({c.profile for c in cases}, {"replica", replica.SECURE})
            self.assertTrue(all(c.steps[0].expect == cases[0].steps[0].expect for c in cases))
            for case in cases:
                step, = case.steps
                self.assertEqual(step.request["tls"], case.profile == replica.SECURE)
                expect = step.expect.fields
                failure = row in (1, 3, 5)
                self.assertEqual(expect["forwarded"], not failure)
                self.assertEqual(expect["result"], "network" if failure else "ok")
                self.assertFalse({"user", "value", "password", "proxyPort", "target"} & step.request.keys())
                for wrong in ({"attempted": False}, {"created": False}, {"forwarded": failure},
                              {"events": ["start", "other-address"]}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**expect, **wrong}, {})

    def test_handshake_is_distinct_from_hello(self):
        for row, expected in ((2, [0]), (8, [0, 2])):
            step, = model.program(row, "uri", False, protocol=True).steps
            self.assertEqual(step.expect.fields["methods"], [expected])
            for wrong in ({"methods": [[2]]}, {"names": ["127.0.0.1"]}, {"names": []}):
                with self.assertRaises(Violation):
                    check(step.expect, {**step.expect.fields, **wrong}, {})

    def test_fresh_replica_and_matching_bootstrap(self):
        plans = [replica.bootstrap(), replica.secure_bootstrap(), *model.histories()]
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 46)
        for profile, group in groups:
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0].name, replica.SETUPS[profile])
            self.assertEqual(group[1].profile, profile)
            self.assertTrue(run.private_socks_group(profile, group))
            self.assertFalse(run.private_socks_group(profile, group[1:]))

    def test_profile_workers_preserve_setup_and_verdict_order(self):
        selected = [(profile, [setup, model.program(1, "options", secure)])
                    for profile, setup, secure in (("replica", replica.bootstrap(), False),
                                                   (replica.SECURE, replica.secure_bootstrap(), True))]
        caller = current_thread()
        together = Barrier(2, timeout=5)

        def record(target, binary, profile, group, report, adapter):
            self.assertIsNot(current_thread(), caller)
            self.assertTrue(run.private_socks_group(profile, group))
            together.wait()
            report["blocked"] = [p.name for p in group]

        with patch.object(run, "mongo_workers", return_value=2), patch.object(run, "run_group", record):
            observed = run.evaluate_groups("mongodb", None, selected, None)
        self.assertEqual(observed["blocked"], [p.name for _, group in selected for p in group])

    def test_only_local_destination_allowed(self):
        member = socks_target.LocalMember(1234, 2345)
        self.assertEqual(member.remap((b"localhost", 2345)), ("127.0.0.1", 1234))
        self.assertEqual(member.sample()["names"], ["localhost"])
        for address in ((b"other.invalid", 2345), (b"localhost", 1234), (None, 2345), (b"127.0.0.1", 80)):
            with self.subTest(address=address):
                member = socks_target.LocalMember(1234, 2345)
                self.assertEqual(member.remap(address), (None, None))
                with self.assertRaises(ValueError):
                    member.sample()

    def test_unregistered_input_cannot_start_fixture(self):
        req = model.program(1, "uri", True).steps[0].request
        with patch("socks_target.listener") as start:
            for port, plan, ca in ((False, req, "ca"), (1, req, None), (1, dict(req, target=1234), "ca"),
                                   (1, dict(req, credential="other"), "ca")):
                with self.assertRaises(ValueError):
                    socks_target.observe(port, plan, Path("java"), ca)
            start.assert_not_called()
        for row in (0, True, 12):
            with self.assertRaises(Unsupported):
                model.program(row, "uri", True)
