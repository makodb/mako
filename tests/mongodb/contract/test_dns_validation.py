from collections import Counter
from pathlib import Path
import unittest
from unittest.mock import patch

import contract
import dns_network
import dns_validation as validate
from mongo80.terms import Violation


class LiveDnsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.local_cases()["dns-public"]

    def test_loopback_and_resolver_are_both_mandatory(self):
        with patch.object(dns_network.socket, "if_nameindex", return_value=[(1, "lo"), (2, "eth0")]):
            with self.assertRaises(ValueError):
                dns_network.isolated()
        with (patch.object(dns_network.socket, "if_nameindex", return_value=[(1, "lo")]),
              patch.object(Path, "read_bytes", side_effect=[b"unexpected", b"expected"])):
            with self.assertRaises(ValueError):
                dns_network.isolated()
        with self.assertRaises(ValueError):
            dns_network.wire_record({"kind": "A", "address": "192.0.2.1"})
        self.assertEqual(dns_network.wire_record({"kind": "TXT", "strings": ["a", "b"]}), '"a" "b"')

    def test_credentials_use_the_monitor_only(self):
        cases = list(validate.instances(self.plans))
        self.assertEqual(Counter(pooled for _, pooled in cases), {True: 67, False: 65})
        self.assertEqual(sum(p.ping for p, _ in cases), 60)
        self.assertEqual(sum(validate.wait_for(p) > 0 for p, _ in cases), 62)
        for p, pooled in cases:
            req = validate.request(p, "test.pem", pooled)
            if "@" in req["uri"]:
                self.assertFalse(req["ping"])
                self.assertTrue(pooled)
                self.assertEqual(req["waitFor"], 3)
            self.assertNotIn("hosts", req)
            self.assertNotIn("seeds", req)
            self.assertNotIn("records", req)

    def test_transport_order_and_later_assertions(self):
        p, = [p for p in self.plans if p.name.endswith("one_result_default_port")]
        initial, inspect, _ = p.steps
        service, host = initial.expect.fields["lookups"]
        queries = [(service, "SRV", "tcp"), (host, "TXT", "tcp")]
        result = {"success": True, "seeds": initial.expect.fields["seeds"].members,
                  "options": inspect.expect.fields["options"], "parsed": {}, "pinged": True, "ok": True,
                  "hosts": list(reversed(p.eventual.fields["hosts"].members))}
        validate.verify(p, result, queries, "tcp")
        with self.assertRaises(Violation):
            validate.verify(p, result, queries, "udp")
        with self.assertRaises(Violation):
            validate.verify(p, result, queries[::-1], "tcp")
        for bad in ({"hosts": result["seeds"]}, {"pinged": False}, {"ok": False}, {"options": {}}):
            with self.assertRaises(Violation):
                validate.verify(p, {**result, **bad}, queries, "tcp")

    def test_rejection_checks_lookup_suppression_and_constructor_error(self):
        p, = [p for p in self.plans if p.name.endswith("uri_with_two_hosts")]
        result = {"success": False, "hasError": True}
        validate.verify(p, result, [], "udp")
        with self.assertRaises(Violation):
            validate.verify(p, result, [("name", "SRV", "udp")], "udp")
        for bad in ({"hasError": False}, {"pinged": True}, {"seeds": []}):
            with self.assertRaises(Violation):
                validate.verify(p, {**result, **bad}, [], "udp")
