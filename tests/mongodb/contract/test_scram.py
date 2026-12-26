"""Separate discovery and speculation from the method that completed authentication."""

from collections import Counter
from copy import deepcopy
from dataclasses import replace
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import run
import scram_target
import targets
from mongo80 import replica, scram_prose as model
from mongo80.terms import Violation, check


class Mechanisms(unittest.TestCase):
    def test_application_backends_use_ordinary_authenticated_listener(self):
        for target in ("memory", "durable"):
            with self.subTest(target=target), TemporaryDirectory() as root, \
                    patch.object(targets.transport, "arguments", return_value=["--auth", "--tlsMode", "requireTLS"]) as tls, \
                    patch.object(targets.subprocess, "Popen", side_effect=OSError) as start:
                with self.assertRaises(OSError), targets.server(target, "binary", Path(root), replica.AUTH_SINGLE):
                    self.fail("fixture started despite unavailable binary")
                tls.assert_called_once_with(Path(root), client=False)
                args, = start.call_args.args
                self.assertEqual(args[-3:], ["--auth", "--tlsMode", "requireTLS"])
                self.assertNotIn("enableTestCommands=1", args)

    def test_only_registered_target_and_matching_private_trust(self):
        plan = model.histories()[0]
        base = dict(profile=plan.profile, port=27017, data=Path("data"), trust=Path("data/transport/ca.pem"))
        for target in ("memory", "durable", "mongodb"):
            fixture = dict(base, target=target)
            self.assertTrue(scram_target.private_fixture(SimpleNamespace(**fixture), plan))
            for invalid in ({"target": "unknown"}, {"profile": "standalone"}, {"trust": Path("other.pem")},
                            {"port": 0}, {"port": True}):
                deployment = SimpleNamespace(**{**fixture, **invalid})
                with self.assertRaises(ValueError):
                    scram_target.observe(deployment, plan, None)

    def test_both_paths_cover_the_matrix_in_isolation(self):
        histories = model.histories()
        self.assertEqual(len({p.name for p in histories}), 28)
        groups = list(run.deployments(histories))
        self.assertEqual(len(groups), 28)
        self.assertTrue(all(len(group) == 1 and model.registered(group[0]) for _, group in groups))
        counts = Counter((p.steps[0].request["loginCase"]["method"], p.steps[0].rules[0]) for p in histories)
        for form in ("uri", "settings"):
            for name, n in (("explicit", 4), ("negotiate", 3), ("denied", 3), ("prepare", 4)):
                self.assertEqual(counts[form, "client.scram_" + name], n)
        self.assertTrue(contract.public_programs(contract.rulebook(), "driver-helpers", contract.helper_programs()))

    def test_prove_the_selected_method_even_if_the_command_succeeds(self):
        plans = {p.name: p.steps[0] for p in model.histories()}
        both = plans["scram_uri_both_plain_default"]
        one = plans["scram_uri_one_plain_default"]
        actual = {"opened": True, "success": True,
                  "events": [{"name": "dbStats", "database": model.DATABASE, "command": {"dbStats": 1}}],
                  "reply": {"ok": 1, "db": model.DATABASE, "collections": 1, "objects": 1},
                  "counters": {"discovery": 1, "speculative": {model.SHA1: 0, model.SHA256: 1},
                               "authenticated": {model.SHA1: 0, model.SHA256: 1}}}
        check(both.expect, actual, {})
        with self.assertRaises(Violation):
            check(one.expect, actual, {})
        actual["counters"]["authenticated"] = {model.SHA1: 1, model.SHA256: 0}
        check(one.expect, actual, {})
        with self.assertRaises(Violation):
            check(both.expect, actual, {})
        actual["counters"]["discovery"] = 0
        with self.assertRaises(Violation):
            check(one.expect, actual, {})

    def test_denial_requires_the_same_error_class_and_no_application_event(self):
        denied = [p.steps[0] for p in model.histories() if not p.steps[0].expect.fields["success"]]
        self.assertEqual(len(denied), 6)
        for call in denied:
            for override in ({"authenticationError": False}, {"events": [{"name": "dbStats"}]}, {"opened": False}):
                with self.assertRaises(Violation):
                    check(call.expect, dict(call.expect.fields, **override), {})

    def test_escape_once_and_only_inside_the_uri(self):
        case = {"user": "roman", "variant": "soft_hyphen", "mechanism": model.SHA256}
        accounts, name, supplied = scram_target.setup(case, "suffix")
        self.assertEqual(accounts, [("IX", "IXsuffix", [model.SHA256]), ("\u2168", "\u2163suffix", [model.SHA256])])
        uri = scram_target.opening(dict(case, method="uri"), name, supplied)
        self.assertEqual((uri["username"], uri["password"]), ("%E2%85%A8", "I%C2%ADVsuffix"))
        raw = scram_target.opening(dict(case, method="settings"), name, supplied)
        self.assertEqual((raw["username"], raw["password"]), ("\u2168", "I\u00adVsuffix"))
        self.assertNotIn("encodedLogin", raw)

    def test_unregistered_case_never_reaches_a_client(self):
        p = deepcopy(model.histories()[0])
        p.steps[0].request["loginCase"]["user"] = "other"
        for changed in (p, replace(p, index=True), replace(p, index=-1)):
            self.assertFalse(model.registered(changed))
            with self.assertRaises(ValueError):
                scram_target.observe(None, changed, None)
            with self.assertRaises(ValueError):
                list(run.deployments([changed]))

    def test_counter_baseline_is_subtracted_recursively(self):
        counts = {"discovery": 3, "speculative": {model.SHA256: 7, model.SHA1: 2}}
        after = {"discovery": 4, "speculative": {model.SHA256: 8, model.SHA1: 2}}
        self.assertEqual(scram_target.delta(counts, after),
                         {"discovery": 1, "speculative": {model.SHA256: 1, model.SHA1: 0}})
