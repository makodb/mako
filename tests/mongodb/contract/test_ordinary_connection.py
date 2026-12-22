from dataclasses import replace
from urllib.parse import parse_qs, urlparse
import unittest

import contract
import client_frames
import driver
import sources
import wire
from mongo80 import ordinary_connection as model
from mongo80.terms import Violation, check
from test_client_compression import legacy


class OrdinaryConnection(unittest.TestCase):
    def test_published_options_cover_both_admitted_deployments(self):
        plans = [p for p in contract.compile_plans("ordinary-connection") if type(p) is model.Connection]
        self.assertEqual(list(plans), model.histories())
        self.assertEqual(len(plans), 4)
        names = {p.name for p in plans if p.profile == "standalone"}
        rows = [r for r in sources.rows("unified") if r["suite"] == model.SUITE + ".json"]
        self.assertEqual({r["history"] for r in rows}, names)
        for p in plans:
            opts = parse_qs(urlparse(driver.connection_string(8712, p, None)).query)
            self.assertEqual(opts["loadBalanced"], [str(p.load_balanced).lower()])
            if p.load_balanced:
                self.assertEqual(opts["directConnection"], ["false"])
            self.assertNotIn("replicaSet", opts)
            for wrong in (replace(p, load_balanced=not p.load_balanced), replace(p, profile="replica"),
                          replace(p, load_balanced=int(p.load_balanced))):
                with self.assertRaises(ValueError):
                    driver.connection_string(8712, wrong, None)
                with self.assertRaisesRegex(ValueError, "load balancing client"):
                    contract.validate([wrong], contract.rulebook(), "client")

    def test_ordinary_server_answers_hello_and_omits_service_id(self):
        for plan in model.probes():
            step, = plan.steps
            self.assertEqual(step.request, {"hello": 1, "loadBalanced": True, "$db": "admin"})
            response = {"ok": 1.0, "isWritablePrimary": True, "maxWireVersion": 25}
            if plan.profile == "router":
                response["msg"] = "isdbgrid"
            check(step.expect, response, {})
            for wrong in ({"ok": 0}, {"serviceId": None}, {"serviceId": "fictional"}):
                with self.assertRaises(Violation):
                    check(step.expect, {**response, **wrong}, {})

    def test_failed_handshake_requires_the_specific_error_before_dispatch(self):
        plan = model.history(True, "standalone")
        expected = plan.steps[0].expect
        frame = wire.frame(4, {"hello": 1, "loadBalanced": True, "$db": "admin"})
        greeting = client_frames.greeting(frame, balance=True)
        error = {"message": model.REASON + ".", "invalidLoadBalancer": True}
        observed = {"success": False, "greetings": [greeting], "events": [], "pings": [], "error": error}
        check(expected, observed, {})
        for wrong in ({"greetings": []}, {"greetings": [greeting, greeting]},
                      {"greetings": [{**greeting, "loadBalanced": 1}]},
                      {"greetings": [client_frames.greeting(frame)]},
                      {"error": {**error, "invalidLoadBalancer": False}}, {"error": {**error, "message": "timeout"}},
                      {"pings": [{"name": "ping", "codec": None}]}, {"events": [{"name": "ping"}]}):
            with self.assertRaises(Violation):
                check(expected, {**observed, **wrong}, {})

    def test_explicit_false_means_omit_the_field(self):
        expected = model.history(False, "router").steps[0].expect.fields["greetings"]
        old = client_frames.greeting(legacy({"isMaster": 1}), balance=True)
        check(expected, [old], {})
        for value in (None, True, False):
            bad = client_frames.greeting(legacy({"isMaster": 1, "loadBalanced": value}), balance=True)
            with self.assertRaises(Violation):
                check(expected, [old, bad], {})
