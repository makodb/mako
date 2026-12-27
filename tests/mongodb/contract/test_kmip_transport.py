"""Verify the separation of proxy and service identity in the KMS model."""

from dataclasses import replace
import unittest

from mongo80 import kmip_transport as m
from mongo80.terms import Unsupported, Violation, check
import kmip_target as target


class KMIPTests(unittest.TestCase):
    def test_requested_names_and_proxy(self):
        self.assertEqual(len(m.histories()), 15)
        self.assertEqual(target.CONNECT.count((m.HOST + ":5696").encode()), 2)
        for route in m.ROUTES:
            for fixture in m.CASES:
                step, = m.program(route, fixture).steps
                expected = step.expect.fields
                self.assertFalse(expected["success"])
                self.assertFalse(expected["events"])
                self.assertEqual(expected["stored"], 0)
                self.assertEqual(expected["names"], [m.HOST])
                self.assertEqual(expected["proxyNames"], ["localhost"] if route == "https" else [])
                self.assertEqual(expected["tunnels"], int(route != "local"))
                self.assertEqual(expected["clients"], expected["requests"])
                self.assertEqual(expected["requests"], int(fixture in ("valid", "named")))
                target.validate(step, expected, False)

    def test_untrusted_inputs_and_wrong_host(self):
        for route, fixture in (("somewhere", "valid"), ("https", "unverified")):
            with self.assertRaises(Unsupported):
                m.program(route, fixture)
        plan = m.program("https", "valid")
        step, = plan.steps
        for delta in ({"route": "remote"}, {"servicePort": 12345}, {"target": "other"}):
            changed = replace(step, request={**step.request, **delta})
            with self.assertRaises(ValueError):
                target.observe(target.vault_build.ADAPTER, 1, replace(plan, steps=(changed,)))
        for delta in ({"names": ["localhost"]}, {"proxyNames": [m.HOST]}, {"tunnels": 0}, {"stored": 1}):
            with self.assertRaises(Violation):
                check(step.expect, {**step.expect.fields, **delta}, {})

    def test_replayed_receipts_need_supported_counts_and_identity(self):
        plan = m.program("https", "wrong-name")
        step, = plan.steps
        sample = step.expect.fields
        rows = [{"history": plan.name, "sample": sample}]
        passed = [(plan.name, 1, step)]
        self.assertEqual(target.summarize(rows, [plan], passed), rows)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [])
        with self.assertRaises(ValueError):
            target.summarize([], [plan], passed)
        for delta in ({"requests": 1}, {"streams": 2}, {"names": ["invalid"]},
                      {"clients": True}, {"events": ["insert"]}, {"private": "value"}):
            with self.assertRaises(ValueError):
                target.validate(step, {**sample, **delta}, False)
