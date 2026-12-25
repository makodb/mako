from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

from mongo80 import oidc, oidc_human as human, oidc_prose as machine
from mongo80.terms import Long, Violation, check
import oidc_target
import run
import sources


class OIDCExamples(unittest.TestCase):
    def test_machine_and_human_links(self):
        rows = sources.rows("oidc_prose")
        self.assertEqual(len({(r["flow"], r["case"]) for r in rows}), 34)
        examples = {"machine": oidc.histories(), "human": human.histories()}
        for flow, plans in examples.items():
            known = {p.name for p in plans}
            group = [r for r in rows if r["flow"] == flow]
            self.assertEqual(len(group), 17)
            for r in group:
                self.assertFalse(set(r["histories"]) - known)
                self.assertEqual(bool(r["histories"]), r["profile"] == "loopback")
            if flow == "machine":
                self.assertEqual([r["case"] for r in group if r["profile"] == "azure"], ["5.1", "5.2"])
                self.assertEqual(len({r["cLine"] for r in group}), 17)
            else:
                self.assertEqual({name for r in group for name in r["histories"]}, known)

    def test_pool_and_private_registration(self):
        first = machine.histories()[0]
        op, = first.steps
        want = op.expect.fields
        self.assertEqual(want["finds"], 1000)
        self.assertEqual(want["authenticatedConnections"], 10)
        self.assertEqual(want["reads"], [100] * 10)
        self.assertEqual(len(want["oidcCallbacks"]), 1)
        altered = deepcopy(first)
        altered.steps[0].request["threads"] = 11
        with patch("socket.socket") as start:
            for plan in altered, replace(first, name="unknown"):
                with self.assertRaises(ValueError):
                    oidc_target.observe(None, 30001, plan)
            start.assert_not_called()

    def test_sasl_errors_and_speculation(self):
        plans = {p.name: p for p in machine.histories()}
        retry = plans["oidc-prose-3-1"].steps[-1]
        cached = plans["oidc-prose-3-3"].steps[-1]
        self.assertEqual(cached.expect.fields["oidcCallbacks"], [])
        self.assertEqual(retry.expect.fields["oidcCallbacks"], [oidc.callback(2)])
        self.assertEqual(retry.request["oidcControl"]["data"]["errorCode"], 18)
        self.assertEqual(plans["oidc-prose-3-3"].steps[-2].request["oidcControl"]["data"]["errorCode"], 20)
        auth = plans["oidc-prose-4-4"].steps
        self.assertEqual(auth[-2].expect.fields["oidcWire"], ["speculative", "insert"])
        self.assertEqual(auth[-1].expect.fields["oidcWire"], ["insert", "saslStart", "insert"])
        for n in (2, 3):
            step = plans[f"oidc-prose-4-{n}"].steps[-1]
            self.assertEqual(len(step.expect.fields["events"]), 1)
            self.assertEqual(step.expect.fields["error"].fields["code"], 18)

    def test_same_session_after_reauthentication(self):
        start, get_id, read, close = machine.session()
        self.assertEqual(start.expect.fields["oidcWire"], ["hello"])
        self.assertTrue(read.request["useSession"])
        self.assertEqual(close.request["api"], "mongoc_client_session_destroy")
        bound = get_id.expect.fields["lsid"]["id"]
        for event in read.expect.fields["events"]:
            expected = event["command"].fields["lsid"]["id"]
            self.assertEqual(expected.name, bound.name)
        self.assertEqual(len(read.expect.fields["events"]), 2)

    def test_refresh_and_rejected_client(self):
        for case in ("2.3", "4.1", "4.2", "4.3", "4.4"):
            step, = human.history(case).steps
            self.assertFalse(step.request["retryReads"])
            self.assertEqual(step.expect["counts"], [1])
            self.assertEqual(step.expect["refresh"][1], case != "4.2")
            with self.assertRaises(Violation):
                check(step.expect, dict(step.expect, counts=[Long(0)]), {})
        for case in human.BLOCKED:
            step, = human.history(case).steps
            self.assertEqual(step.expect["callbacks"], [])
            with self.assertRaises(Violation):
                check(step.expect, dict(step.expect, results=["created"]), {})
