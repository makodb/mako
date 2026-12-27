from dataclasses import replace
import struct
import unittest
from unittest.mock import patch

import bsoncodec
import client_frames
import contract
import driver
import message_codec
from mongo80 import client_compression as model
from mongo80.terms import Violation, check
import wire


def legacy(doc, flags=4):
    body = struct.pack("<i", flags) + b"admin.$cmd\0" + struct.pack("<ii", 0, -1) + bsoncodec.encode(doc)
    return struct.pack("<iiii", len(body) + 16, 17, 0, 2004) + body


class ClientCodecTests(unittest.TestCase):
    def test_copy_isolation_and_replacement(self):
        p = model.session("probe", "zlib,unknown,snappy", False)
        getters = [s for s in p.steps if s.request["api"] == model.GET]
        self.assertEqual([s.expect.fields["names"] for s in getters],
                         [[], ["snappy", "zstd", "zlib"], ["zlib", "snappy"], [], [], ["zlib", "snappy"]])
        self.assertEqual([s.expect.fields["warned"] for s in p.steps if s.request["api"] == model.SET],
                         [False, True, False])
        for step in p.steps[:-2]:
            self.assertEqual(step.expect.fields["events"], [])
        self.assertEqual(getters[-1].request["source"], "original")
        with self.assertRaises(Violation):
            check(getters[-1].expect, {"success": True, "events": [], "names": []}, {})

    def test_connection_metadata_covers_both_pinned_handshakes(self):
        common = {"helloOk": True, "compression": ["snappy", "zstd"], "backpressure": "2"}
        old = legacy({"isMaster": 1, **common})
        new = wire.frame(4, {"hello": 1, **common, "$db": "admin", "apiVersion": "1"})
        for data, api in ((old, False), (new, True)):
            item = client_frames.greeting(data)
            rule = model.trace(common["compression"], api)["handshakes"]
            check(rule, [item, item], {})
            for bad in ([], [{**item, "compression": ["zstd", "snappy"]}],
                        [item, {**item, "apiVersion": None if api else "1"}],
                        [item, {**item, "declaration": {**item["declaration"], "apiStrict": False}}]):
                with self.assertRaises(Violation):
                    check(rule, bad, {})
        for bad in (old[:-2], legacy({"isMaster": 1}, 0), wire.frame(30, {"ping": 1}),
                    message_codec.wrap(new, "zstd")):
            with self.assertRaises(Violation):
                client_frames.greeting(bad)

    def test_observe_application_codec_independently_of_command_events(self):
        expected = model.trace(["zstd", "snappy"], False)["requests"]
        items = []
        for name in ("insert", "find", "getMore"):
            msg = wire.frame(1, {name: "c", "privateData": "not retained", "$db": "contract"})
            wrapped = message_codec.wrap(msg, "zstd")
            items.append(client_frames.summary(wrapped))
        check(expected, items, {})
        self.assertNotIn("privateData", repr(items))
        with self.assertRaises(Violation):
            check(expected, [*items[:2], client_frames.summary(msg)], {})
        with self.assertRaises(Violation):
            check(expected, [*items[:2], client_frames.summary(message_codec.wrap(msg, "snappy"))], {})

    def test_registered_histories_only(self):
        plan = model.histories()[0]
        for changed in (replace(plan, profile="secure"), replace(plan, steps=plan.steps[1:]),
                        replace(plan, name="unknown")):
            with self.assertRaises(ValueError):
                contract.validate([changed], contract.rulebook(), "client")
            with patch("client_frames.observe") as observe, self.assertRaises(ValueError):
                driver.observe(None, 1, changed)
            observe.assert_not_called()
        for port in (0, True, "other", (2, 3), 65536):
            with self.assertRaises(ValueError), client_frames.observe(port):
                self.fail("invalid observer started")
