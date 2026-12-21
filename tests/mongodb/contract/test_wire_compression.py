from dataclasses import replace
from itertools import permutations
import struct
import unittest
from unittest.mock import Mock
import zlib

import contract
import message_codec as codec
from mongo80 import wire_compression as model
from mongo80.terms import Unsupported, Violation, check
from test_wire import response
import wire


class CompressionContract(unittest.TestCase):
    def test_distinct_order_preserving_intersection(self):
        for order in permutations(model.IDS):
            with self.subTest(order=order):
                history = model.session(order)
                handshake, *commands = history.steps
                self.assertIsNone(handshake.compressor)
                self.assertEqual(handshake.request["compression"], list(order))
                pattern = handshake.expect.fields["compression"]
                check(pattern, list(order), {})
                with self.assertRaises(Violation):
                    check(pattern, list(reversed(order)), {})
                self.assertEqual(model.negotiate(order, (order[2], order[0])), (order[0], order[2]))
                self.assertEqual(model.negotiate(order, ()), ())
                self.assertTrue(all(s.compressor == order[0] for s in commands))
        for offer in (("bad",), ("zlib", "zlib"), (1,)):
            with self.assertRaises(Unsupported):
                model.negotiate(offer)

    def test_empty_offer_never_compresses_and_excludes_reply_field(self):
        plan = model.session(())
        self.assertTrue(all(s.compressor is None for s in plan.steps))
        self.assertIn("compression", plan.steps[0].expect.absent)
        self.assertFalse(any("wire.envelope" in s.rules for s in plan.steps))

    def test_control_commands_and_reset_are_plain(self):
        first = model.session(("snappy",)).steps[0]
        for command in ("HELLO", "isMaster", "saslStart", "saslContinue", "getnonce",
                        "authenticate", "createUser", "updateUser", "copydbSaslStart",
                        "copydbgetnonce", "copydb"):
            self.assertIsNone(replace(first, request={command: 1}).compressor)
        plain = Mock()
        wire.dispatch(plain, 1, first, {})
        self.assertEqual(plain.sendall.call_args.args[0], wire.frame(1, first.request))

    def test_no_forged_codec_or_stale_socket(self):
        plan = model.session(("zlib",))
        first, ping, *steps = plan.steps
        for bad in ((ping, *steps), (first, replace(ping, negotiated=("zstd",)), *steps),
                    (first, replace(ping, reopen_before=True), *steps)):
            with self.assertRaisesRegex(ValueError, "compression"):
                contract.validate([replace(plan, steps=bad)], contract.rulebook())


class CompressionAdapter(unittest.TestCase):
    def test_document_sequences_and_silent_flags_are_inner_bytes(self):
        for name, identifier in model.IDS.items():
            steps = model.session((name,)).steps
            for number, step in enumerate(steps[1:4], 2):
                connection = Mock()
                wire.dispatch(connection, number, step, {})
                wrapped = connection.sendall.call_args.args[0]
                unwrapped = wire.frame(number, step.request, step.sequence, step.flags)
                header = struct.unpack_from("<iiiiiiB", wrapped)
                self.assertEqual(header, (len(wrapped), number, 0, 2012, 2013, len(unwrapped) - 16, identifier))
                self.assertEqual(codec.unwrap(wrapped, (name,)), unwrapped)
                if name == "zlib":
                    self.assertEqual(zlib.decompress(wrapped[25:]), unwrapped[16:])

    def test_per_frame_codec_and_checksum_coverage(self):
        obj = {"ok": 1, "data": ["圧縮"] * 8}
        reply = response(obj, flags=1)
        offered = tuple(model.IDS)
        self.assertEqual(wire.reply(reply, 71, offered), obj)
        for name in model.IDS:
            wrapped = codec.wrap(reply, name)
            self.assertEqual(wire.reply(wrapped, 71, offered), obj)
            with self.assertRaisesRegex(Violation, "unnegotiated"):
                wire.reply(wrapped, 71, tuple(k for k in offered if k != name))
            with self.assertRaisesRegex(Violation, "checksum"):
                wire.reply(codec.wrap(reply[:-1] + bytes([reply[-1] ^ 1]), name), 71, offered)
            with self.assertRaisesRegex(Violation, "header"):
                wire.reply(wrapped, 70, offered)

    def test_plain_or_negotiated_hello_read_one_frame_at_a_time(self):
        hello = model.session(("zstd", "snappy", "zlib")).steps[0]
        obj = {"ok": 1, "compression": list(hello.negotiated)}
        reply = response(obj)
        for data in (reply, codec.wrap(reply, "snappy")):
            stream = Mock()
            stream.recv.side_effect = [data[:4], data[4:13], data[13:]]
            self.assertEqual(wire.completion(stream, 71, hello), obj)

    def test_invalid_headers_or_sizes_never_reach_bson(self):
        reply = response({"ok": 1, "x": "hello"})
        for name in model.IDS:
            good = codec.wrap(reply, name)
            for offset, new_value in ((0, len(good) - 1), (16, 2012), (16, 2004), (20, -1),
                                      (20, 9), (20, codec.MAX_FRAME - 15), (20, len(reply) - 17),
                                      (20, len(reply) - 15)):
                altered = bytearray(good)
                struct.pack_into("<i", altered, offset, new_value)
                with self.subTest(codec=name, offset=offset), self.assertRaises(Violation):
                    wire.reply(bytes(altered), 71, (name,))
            for msg in (good[:24] + b"\xff" + good[25:], good[:25],
                        struct.pack("<i", len(good) - 1) + good[4:-1]):
                with self.assertRaises(Violation):
                    wire.reply(msg, 71, (name,))
