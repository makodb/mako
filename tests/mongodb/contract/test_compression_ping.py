from copy import deepcopy
from dataclasses import replace
import io
import unittest

import compression_target
import contract
import driver
from mongo80 import compression_ping as model
from mongo80.terms import Violation, check


class CompressionPing(unittest.TestCase):
    def test_profiles_and_offers(self):
        plans = model.histories()
        self.assertEqual(len(plans), 17)
        self.assertEqual(model.arguments(model.ONE), ["--networkMessageCompressors", "snappy", "-vvv"])
        selected = [1, None, 1, 1, 2, 1, 1, 1, 1, None, None, 2, 2, 1, 1, None, None]
        for p, codec in zip(plans, selected, strict=True):
            call, = p.steps
            offer = call.request["compressorOffer"]
            self.assertIn("&compressors=" + offer, driver.connection_string(27118, p, None))
            self.assertEqual(call.expect.fields["unsupportedCompressor"], offer == "snoopy" or offer in model.MIXED)
            trace = call.expect.fields["transport"]
            self.assertEqual(trace["requests"], [{"name": "ping", "codec": codec}])
            offered = [k for k in offer.split(",") if k in ("zlib", "snappy", "zstd")]
            self.assertEqual(trace["handshakes"][0]["compression"], offered)
            if not offered:
                with self.assertRaises(Violation):
                    check(trace["handshakes"], [{**trace["handshakes"][0], "compression": None}], {}, "empty list")
            self.assertTrue(contract.registered_compression(p, "client"))
            edited = replace(call, request={**call.request, "compressorOffer": "zstd"})
            with self.assertRaisesRegex(ValueError, "unregistered ping"):
                driver.connection_string(27118, replace(p, steps=(edited,)), None)

    def test_server_set_and_example_stay_independent(self):
        step, = model.program(model.ONE, "zlib,snappy").steps
        event = {"name": "ping", "database": "admin", "command": {"ping": 1}}
        actual = {"events": [event], "reply": {"ok": 1}, "success": True, "unsupportedCompressor": False,
                  "transport": {"handshakes": [model.client_compression.trace(["zlib", "snappy"], False)["handshakes"].member],
                                "server": {"compression": ["snappy"]}, "requests": [{"name": "ping", "codec": 1}],
                                "decompressed": ["snappy"]}}
        check(step.expect, actual, {})
        with self.assertRaises(Violation):
            check(step.review.expect, actual, {})
        altered = deepcopy(actual)
        altered["transport"]["requests"][0]["codec"] = 2
        for expect in (step.expect, step.review.expect):
            with self.assertRaises(Violation):
                check(expect, altered, {})
        altered["transport"]["decompressed"] = ["zlib"]
        check(step.review.expect, altered, {})
        with self.assertRaises(Violation):
            check(step.expect, altered, {})

    def test_log_is_bound_to_the_greeting(self):
        rows = (b'{"id":22927,"ctx":"conn14","attr":{"compressor":"zstd"}}\n'
                b'{"id":22927,"ctx":"conn1","attr":{"compressor":"snappy"}}\n'
                b'{"id":999,"ctx":"conn1","attr":{"compressor":"zlib"}}\n')
        self.assertEqual(compression_target.decompressed(io.BytesIO(rows), 1), ["snappy"])
        for number in (None, 0, True, 2):
            with self.assertRaises(Violation):
                compression_target.decompressed(io.BytesIO(rows), number)
