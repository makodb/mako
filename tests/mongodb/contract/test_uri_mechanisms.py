"""Offline URI getters and the matching private handshake without user information."""

from dataclasses import replace
import unittest
from urllib.parse import parse_qs, urlsplit

import client_frames
import driver
from mongo80 import handshake_mechanisms as peer, uri_mechanisms as model
from mongo80.terms import Violation, check
from test_client_compression import legacy


class Credentials(unittest.TestCase):
    def test_absence_on_wire(self):
        self.assertEqual(len(peer.CASES), len(peer.SOURCES) + len(peer.RESPONSES))
        self.assertEqual(len(peer.SOURCES), 8)
        fields = {"driver": {"name": "mongoc", "version": "2.6.1"}, "os": {"type": "linux"}}
        hello = {"isMaster": 1, "helloOk": True, "client": fields}
        for case in peer.SOURCES:
            plan, _ = case.compile()
            uri = urlsplit(driver.connection_string(27017, plan, None))
            self.assertIsNone(uri.username)
            self.assertEqual(uri.path, "/" + case.database)
            self.assertEqual(parse_qs(uri.query).get("authSource"), [case.source] if case.source else None)
            check(case.greeting(), client_frames.greeting(legacy(hello), metadata=True), {})
            for key in ("saslSupportedMechs", "speculativeAuthenticate"):
                greeting = client_frames.greeting(legacy({**hello, key: None}), metadata=True)
                self.assertEqual(greeting["authFields"], [key])
                with self.assertRaises(Violation):
                    check(case.greeting(), greeting, {})
            with self.assertRaisesRegex(ValueError, "unregistered"):
                peer.settings(replace(plan, retry_reads=True))

    def test_parser_only(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 63)
        for plan in plans:
            initial = plan.steps[0]
            self.assertTrue(all(s.request["api"].startswith("mongoc_uri_") for s in plan.steps))
            self.assertFalse(any(s.command for s in plan.steps))
            self.assertTrue(initial.request["uri"].split("/")[2].endswith("host.example.test"))
            result = initial.expect.fields
            if result["success"]:
                self.assertFalse(result["hasError"])
                self.assertEqual(plan.steps[-1].request["api"], "mongoc_uri_destroy")
            else:
                self.assertEqual(len(plan.steps), 1)
                self.assertTrue(result["invalidArgument"])
                self.assertTrue(result["message"])
        matrix = list(model.environments())
        self.assertEqual(sum(p.steps[0].expect.fields["success"] for p in matrix), 12)
        self.assertEqual(sum(p.steps[0].expect.fields["success"] for p in model.kerberos()), 7)
        self.assertEqual(sum(p.steps[0].expect.fields["success"] for p in model.sources()), 8)
