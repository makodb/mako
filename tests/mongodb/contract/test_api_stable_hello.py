from dataclasses import replace
import unittest

from mongo80 import api_stable_hello as m
from mongo80.terms import Long, SameInteger
import contract
import run
import sources
import stable_fields


class StableHello(unittest.TestCase):
    def test_compression_control_cannot_enable_a_codec(self):
        h = m.ordinary("compression", driver=False)
        self.assertTrue(contract.registered_compression(h, "wire"))
        first, follow = h.steps
        other = replace(first, request={**first.request, "compression": ["zlib"]})
        self.assertFalse(contract.registered_compression(replace(h, steps=(other, follow)), "wire"))

    def test_all_hello_declarations_on_the_wire(self):
        rows = sources.rows("declarations")
        fields, _ = stable_fields.inventory(rows)
        for driver in (True, False):
            programs = {h.name: ("all", h) for h in m.histories(driver=driver)}
            sites = stable_fields.collect(programs, rows, set())["sites"]
            actual = {fields[i]["path"] for s in sites for i in s["fields"] if fields[i]["command"] == "hello"}
            expected = {f["path"] for f in fields if f["command"] == "hello"}
            self.assertEqual(len(expected), 16)
            wire_only = {"client", "internalClient", "internalClient.minWireVersion",
                         "internalClient.maxWireVersion", "speculativeAuthenticate"}
            self.assertEqual(actual, expected - wire_only if driver else expected)
            self.assertTrue(all(s["mode"] == ("client" if driver else "inline") for s in sites))

    def test_metadata_is_supplied_once_and_stays_visible(self):
        h = m.metadata()
        first, before, duplicate, follow, marker, after = h.steps
        self.assertEqual(first.request["client"], m.METADATA)
        self.assertNotEqual(duplicate.request["client"], m.METADATA)
        self.assertEqual(duplicate.expect.fields["code"], 186)
        self.assertNotIn("apiStrict", before.request)
        self.assertEqual(before, after)
        self.assertIsInstance(follow.expect.fields["connectionId"], SameInteger)
        self.assertEqual(marker.request["speculativeAuthenticate"], {"saslStart": 1})
        self.assertTrue(run.independent_tail(h, 3))
        self.assertFalse(run.independent_tail(h, 1))
        self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 3))

    def test_topology_has_a_wait_and_an_int64_counter(self):
        first, next_hello = m.ordinary("topologyVersion", driver=True).steps[1:]
        body = first.expect.fields["events"][0]["command"].fields
        self.assertIs(type(body["topologyVersion"]["counter"]), Long)
        self.assertEqual(body["maxAwaitTimeMS"], 0)
        for field in ("maxAwaitTimeMS", "topologyVersion"):
            self.assertNotIn(field, next_hello.expect.fields["events"][0]["command"].fields)
