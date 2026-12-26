"""Ordered intersections, socket scope and compressed cursor continuation."""

from dataclasses import replace
from io import BytesIO
from itertools import permutations
import struct
import unittest
from unittest.mock import Mock, patch

import contract
import driver
import message_codec
import wire
from mongo80 import client_compression as client
from mongo80 import exhaust, wire_compression as codec
from mongo80.terms import Long, Unsupported, Violation, check


def socket(*frames):
    return Mock(recv=BytesIO(b"".join(frames)).read)


def batch(index, response_to, more, compressor):
    name = "contract.flow_compression_exhaust_" + compressor
    cursor = {"ns": name, "id": Long(0 if index == 3 else 400 + index),
              "nextBatch": exhaust.rows()[2 * index + 2:2 * index + 4]}
    request = struct.pack("<ii", 0, response_to)
    return wire.answer(request, 50 + index, {"ok": 1, "cursor": cursor}, more=more)


class CompressorSelections(unittest.TestCase):
    def test_all_server_sets_and_client_permutations(self):
        self.assertEqual(len({frozenset(names) for names in codec.SERVERS.values()}), 8)
        offers = {names for n in range(4) for names in permutations(codec.IDS, n)}
        self.assertEqual(set(codec.offers()), offers)
        self.assertEqual(len(offers), 16)
        for profile, enabled in codec.SERVERS.items():
            if profile != codec.DEFAULT:
                self.assertEqual(codec.arguments(profile),
                                 ["--networkMessageCompressors", ",".join(enabled) or "disabled"])
            for offer in offers:
                expected = [name for name in offer if name in enabled]
                p = codec.session(offer, profile)
                first, *operations = p.steps
                self.assertEqual(p.profile, profile)
                self.assertTrue(contract.registered_compression(p, "wire"))
                self.assertEqual(first.request["compression"], list(offer))
                self.assertIsNone(first.compressor)
                self.assertEqual(first.expect.fields.get("compression"), expected or None)
                self.assertEqual("compression" in first.expect.absent, not expected)
                self.assertTrue(all(s.negotiated == tuple(expected) for s in operations))
                self.assertTrue(all(s.compressor == next(iter(expected), None) for s in operations))
        with self.assertRaises(Unsupported):
            codec.arguments("compress-unknown")
        # Extra empty offers in the ordinary grammar and strict v1 histories.
        cases = contract.compressor_cases("wire")
        for name in ("typed_hello_compression", "api_stable_hello_compression"):
            self.assertEqual(cases[name].steps[0].request["compression"], [])
        self.assertIs(cases["api_stable_hello_compression"].steps[0].request["apiStrict"], True)
        self.assertEqual(len(cases), 128 + 24 + 3 + 2)

    def test_both_client_greetings_keep_the_offer_but_choose_the_first_shared_codec(self):
        registered = contract.compressor_cases("client")
        sizes = {name for name in registered if name.startswith("driver-message-")}
        self.assertEqual(sizes, {"driver-message-one", "driver-message-two", "driver-message-large"})
        pings = {name for name in registered if name.startswith(("driver-ping-both-", "driver-ping-snappy-"))}
        self.assertEqual(len(pings), 5 + 2 * 6)
        inputs = {name for name in registered if name.startswith("driver-input-")}
        self.assertEqual(inputs, {"driver-input-" + greeting + codec_name
                                  for greeting in ("api_", "legacy_")
                                  for codec_name in ("snappy", "zstd", "zlib", "plain")})
        self.assertEqual(len(registered.keys() - sizes - pings - inputs), 6 + 8 + 2 * 128)
        cases = set()
        for p in client.extended():
            transport = p.steps[-1].expect.fields["transport"]
            requests = transport["requests"]
            handshake = transport["handshakes"].member
            enabled = codec.SERVERS[p.profile]
            offer = tuple(handshake["compression"])
            selected = next((codec.IDS[n] for n in offer if n in enabled), None)
            self.assertEqual([item["codec"] for item in requests], [selected] * 3)
            self.assertEqual([item["name"] for item in requests], ["insert", "find", "getMore"])
            self.assertEqual(handshake["name"], "hello" if handshake["opcode"] == 2013 else "isMaster")
            cases.add((p.profile, offer, handshake["opcode"]))
        self.assertEqual(len(cases), 2 * 128)

    def test_an_altered_offer_or_server_profile_cannot_reach_the_relay(self):
        p = next(client.extended())
        rules = contract.rulebook()
        for bad in (replace(p, profile="compress-disabled"), replace(p, steps=p.steps[1:])):
            with self.assertRaisesRegex(ValueError, "compression"):
                contract.validate([bad], rules, "client")
            with patch("client_frames.observe") as relay, self.assertRaises(ValueError):
                driver.observe(None, 1, bad)
            relay.assert_not_called()
        raw = codec.session(("snappy", "zlib"), "compress-zlib")
        first, ping, *rest = raw.steps
        for bad in (replace(raw, profile=codec.DEFAULT),
                    replace(raw, steps=(first, replace(ping, negotiated=("snappy",)), *rest)),
                    replace(raw, steps=(replace(first, request={**first.request, "hello": True}), ping, *rest))):
            with self.assertRaisesRegex(ValueError, "compression"):
                contract.validate([bad], rules)

    def test_reset_before_new_handshake_on_plain_and_tls_connections(self):
        for tls in (False, True):
            for previous, new in (((), ("snappy",)), (("zstd",), ()), (("zlib",), ("zstd",))):
                p = codec.reconnect(previous, new, tls=tls)
                fresh, = [s for s in p.steps if type(s) is codec.Reconnect]
                self.assertEqual(fresh.command, "hello")
                self.assertIsNone(fresh.compressor)
                self.assertEqual(p.steps[1].compressor, next(iter(previous), None))
                after = p.steps[p.steps.index(fresh) + 1]
                self.assertEqual(after.compressor, next(iter(new), None))
                self.assertEqual(after.flags, 0 if tls else 1)
                env = {}
                check(p.steps[0].expect.fields["connectionId"], Long(71), env)
                identity = fresh.expect.fields["connectionId"]
                check(identity, 72, env)
                for wrong in (0, True, 71, Long(71)):
                    with self.assertRaises(Violation):
                        check(identity, wrong, env)
                stale = codec.Packet(**vars(fresh))
                changed = replace(p, steps=tuple(stale if s is fresh else s for s in p.steps))
                self.assertFalse(contract.registered_compression(changed, "wire"))

    def test_no_tls_checksum_even_in_a_valid_compressed_frame(self):
        step = codec.reconnect(("snappy",), (), tls=True).steps[1]
        for flags in (0, 1):
            frame = bytearray(wire.frame(16, {"ok": 1}, flags=flags))
            struct.pack_into("<i", frame, 8, 2)
            if flags:
                struct.pack_into("<I", frame, len(frame) - 4, wire.crc32c(frame[:-4]))
            data = message_codec.wrap(bytes(frame), "snappy")
            self.assertEqual(wire.reply(data, 2, step.negotiated), {"ok": 1})
            if flags:
                with self.assertRaisesRegex(Violation, "checksum"):
                    wire.completion(socket(data), 2, step)
            else:
                self.assertEqual(wire.completion(socket(data), 2, step), {"ok": 1})


class CompressedExhaust(unittest.TestCase):
    def test_one_request_and_three_pushed_messages(self):
        for name in codec.IDS:
            turns = codec.streaming(name).steps[3:7]
            frames = [message_codec.wrap(batch(i, 49 + i if i else 4, i != 3, name), name)
                      for i in range(4)]
            stream, env, peer = wire.ResponseStream(), {"cursor1": Long(399)}, socket(*frames)
            for i, turn in enumerate(turns, 4):
                stream.exchange(peer, i, turn, env)
            self.assertEqual((stream.sent, stream.pushed, stream.previous), (1, 3, None))
            peer.sendall.assert_called_once()
            request = message_codec.unwrap(peer.sendall.call_args.args[0], (name,))
            self.assertEqual(struct.unpack_from("<I", request, 16)[0], exhaust.ALLOWED)

    def test_each_batch_has_its_own_checked_header(self):
        first, second = codec.streaming("snappy").steps[3:5]
        front = batch(0, 4, True, "snappy")
        next_batch = batch(1, 50, True, "snappy")
        for bad in (next_batch, message_codec.wrap(next_batch, "zlib"),
                    message_codec.wrap(batch(1, 4, True, "snappy"), "snappy")):
            stream, env = wire.ResponseStream(), {"cursor1": Long(399)}
            peer = socket(message_codec.wrap(front, "snappy"), bad)
            stream.exchange(peer, 4, first, env)
            with self.assertRaises(Violation):
                stream.exchange(peer, 5, second, env)
            peer.sendall.assert_called_once()
        plain = codec.streaming("zlib").steps[3]
        wire.ResponseStream().exchange(socket(batch(0, 4, False, "zlib")), 4, plain, {"cursor1": Long(399)})
