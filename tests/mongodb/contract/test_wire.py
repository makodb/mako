import struct
import unittest

import contract
import bsoncodec
from mongo80 import corpus_storage
from mongo80.terms import Binary, Long, Millis, ObjectId, Violation, check
import wire


def response(doc, *, response_to=71, flags=0, opcode=2013, extra=b""):
    payload = b"\0" + bsoncodec.encode(doc) + extra
    length = 20 + len(payload) + 4 * (flags & 1)
    data = struct.pack("<iiiiI", length, 9, response_to, opcode, flags) + payload
    return data + (struct.pack("<I", wire.crc32c(data)) if flags & 1 else b"")


class FramingTests(unittest.TestCase):
    def test_bson_grammar(self):
        # Example "hello": "world" from the BSON grammar.
        data = bytes.fromhex("160000000268656c6c6f0006000000776f726c640000")
        self.assertEqual(bsoncodec.encode({"hello": "world"}), data)
        self.assertEqual(bsoncodec.decode(data), {"hello": "world"})
        values = {"nested": [None, [], True, {}, Long(1), -(2**31), "a\0b", 0.5],
                  "oid": ObjectId(bytes(range(12))), "date": Millis(-3456),
                  "bin": Binary(b"\x01\x00\x02")}
        check(values, bsoncodec.decode(bsoncodec.encode(values)), {})
        self.assertEqual(list(bsoncodec.decode(bsoncodec.encode(values))), list(values))

    def test_typed_encoding_for_all_ground_steps(self):
        for history in contract.compile_plans():
            for step in history.steps:
                if not list(contract.handles(step.request)):
                    request = bsoncodec.prepare_request(step.request, generate=lambda _: "offline-marker")
                    corpus = bool({corpus_storage.RAW, corpus_storage.CLIENT,
                                   corpus_storage.COLUMN_RULE, corpus_storage.COLUMN_CLIENT}.intersection(step.rules))
                    check(request, bsoncodec.decode(bsoncodec.encode(request), corpus=corpus), {})

    def test_corruption(self):
        for raw in ("04000000", "0500000001", "050000000000", "0800000008610200",
                    "090000000861000200", "0b0000000a61000a610000"):
            with self.subTest(raw=raw), self.assertRaises(Violation):
                bsoncodec.decode(bytes.fromhex(raw))

    def test_header_rejections(self):
        value = {"ok": 1.0}
        good = response(value)
        self.assertEqual(wire.reply(good, 71), value)
        self.assertEqual(wire.reply(response(value, flags=1 << 30), 71), value)
        for msg in (good[:-1], good + b"\0", response(value, opcode=1),
                    response(value, response_to=72), response(value, flags=2),
                    response(value, flags=4), response(value, flags=1 << 16),
                    response(value, extra=good[20:]), good[:20] + b"\1" + good[21:]):
            with self.assertRaises(Violation):
                wire.reply(msg, 71)

    def test_checksum(self):
        self.assertEqual(wire.crc32c(b"123456789"), 0xe3069283)
        msg = response({"ok": 1}, flags=1)
        self.assertEqual(wire.reply(msg, 71), {"ok": 1})
        with self.assertRaisesRegex(Violation, "checksum"):
            wire.reply(msg[:-1] + bytes([msg[-1] ^ 1]), 71)

    def test_sequence_structure(self):
        body = {"insert": "c", "documents": [{"_id": 2}, {"_id": 1}], "$db": "db"}
        msg = wire.frame(22, body, "documents")
        self.assertEqual(struct.unpack_from("<iiiiI", msg), (len(msg), 22, 0, 2013, 0))
        self.assertEqual(msg[20], 0)
        reader = bsoncodec.Reader(msg[21:])
        self.assertEqual(reader.document(), {"insert": "c", "$db": "db"})
        self.assertEqual(reader.take(1), b"\1")
        expected = reader.end - reader.pos
        self.assertEqual(reader.number("i"), expected)
        self.assertEqual(reader.take(10), b"documents\0")
        self.assertEqual([reader.document(), reader.document()], body["documents"])
        self.assertEqual(reader.pos, reader.end)
