from dataclasses import replace
import struct
import unittest
from unittest.mock import Mock

import bsoncodec
import contract
from mongo80 import legacy_hello
from mongo80.terms import Violation, check
import wire


def response(doc, *, opcode=1, flags=0, cursor=0, start=0, count=1, previous=22, suffix=b""):
    payload = bsoncodec.encode(doc) + suffix
    return struct.pack("<iiiiIqii", 36 + len(payload), 3, previous, opcode, flags, cursor, start, count) + payload


class LegacyHelloTests(unittest.TestCase):
    def test_exact_handshake_frames_followed_by_op_msg(self):
        seen = []
        for plan in legacy_hello.histories():
            greeting, modern, ping = plan.steps
            msg = wire.query_hello(22, greeting)
            data = bsoncodec.Reader(msg)
            self.assertEqual(struct.unpack("<iiiiI", data.take(20)),
                             (len(msg), 22, 0, 2004, 4 if greeting.secondary_ok else 0))
            self.assertEqual(data.cstring("collection"), "admin.$cmd")
            self.assertEqual((data.number("i"), data.number("i")), (0, greeting.limit))
            self.assertEqual(data.document(), greeting.request)
            self.assertNotIn("$db", greeting.request)
            self.assertEqual(data.pos, data.end)
            for step in (modern, ping):
                connection = Mock()
                wire.dispatch(connection, 23, step, {})
                self.assertEqual(struct.unpack_from("<i", connection.sendall.call_args.args[0], 12), (2013,))
            seen.append((greeting.command, greeting.limit))
        self.assertCountEqual(seen, [(name, n) for name in ("hello", "isMaster", "ismaster") for n in (1, -1)])

    def test_legacy_reply_contract_is_closed_correlated_and_has_exactly_one_document(self):
        doc = {"ok": 1}
        frame = response(doc, flags=0xffff_fffc)
        self.assertEqual(wire.query_reply(frame, 22), doc)
        for bad in (response(doc, opcode=2013), response(doc, previous=7), response(doc, flags=1),
                    response(doc, flags=2), response(doc, cursor=3), response(doc, start=1),
                    response(doc, count=2), response(doc, suffix=bsoncodec.encode(doc)), frame[:-1], b""):
            with self.assertRaises(Violation):
                wire.query_reply(bad, 22)
        connection = Mock()
        connection.recv.side_effect = [frame[:4], frame[4:19], frame[19:]]
        self.assertEqual(wire.completion(connection, 22, next(legacy_hello.histories()).steps[0]), doc)
        connection.recv.side_effect = [struct.pack("<i", wire.MAX_FRAME + 1)]
        with self.assertRaises(Violation):
            wire.completion(connection, 22, next(legacy_hello.histories()).steps[0])

    def test_modern_role_precedes_the_legacy_field(self):
        valid = {"ok": 1, "minWireVersion": 0, "maxWireVersion": 25, "maxBsonObjectSize": 1,
                 "maxMessageSizeBytes": 1, "maxWriteBatchSize": 1, "ismaster": True}
        for plan in legacy_hello.histories():
            first = plan.steps[0]
            check(first.expect, {**valid, "isWritablePrimary": True}, {})
            if first.command == "hello":
                with self.assertRaises(Violation):
                    check(first.expect, valid, {})
            else:
                check(first.expect, valid, {})
            for change in ({"isWritablePrimary": False}, {"helloOk": 1}, {"maxWireVersion": 24}):
                with self.assertRaises(Violation):
                    check(first.expect, {**valid, **change}, {})

    def test_general_legacy_commands_cannot_enter_a_schedule(self):
        plan = next(legacy_hello.histories())
        first, *rest = plan.steps
        forged = replace(first, request={"find": "rows"})
        with self.assertRaises(Violation):
            wire.query_hello(1, forged)
        for steps in ((forged, *rest), (*rest, first), (first, first, *rest)):
            with self.assertRaisesRegex(ValueError, "legacy handshake"):
                contract.validate([replace(plan, steps=steps)], contract.rulebook())
