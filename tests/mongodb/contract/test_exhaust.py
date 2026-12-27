from dataclasses import replace
from io import BytesIO
from itertools import product
import struct
import unittest
from unittest.mock import Mock, patch

import bsoncodec
import contract
from mongo80 import exhaust
from mongo80.terms import Long, ObjectId, Unsupported, Violation, check
import wire


def message(ident, previous, body, more=False, checksum=False):
    flags = 2 * int(more) + int(checksum)
    encoded = b"\x00" + bsoncodec.encode(body)
    size = 20 + len(encoded) + 4 * int(checksum)
    data = struct.pack("<iiiiI", size, ident, previous, 2013, flags) + encoded
    return data + (struct.pack("<I", wire.crc32c(data)) if checksum else b"")


def batch(i):
    return {"ok": 1.0, "cursor": {"id": Long(0 if i == 3 else 400 + i),
                                   "ns": "contract.flow_find_standalone",
                                   "nextBatch": exhaust.rows()[2*i + 2:2*i + 4]}}


def connection(*items):
    source = BytesIO(b"".join(items))
    return Mock(recv=source.read)


class ExhaustTests(unittest.TestCase):
    def test_every_choice_of_early_return_uses_current_handle_without_overlapping_requests(self):
        steps = exhaust.cursor("standalone", False).steps[2:6]
        for flags in product((False, True), repeat=3):
            frames, expected = [], []
            for i, more in enumerate((*flags, False)):
                pushed = i and flags[i - 1]
                previous = i - 1 if pushed else 3 + i
                frames.append(message(i, previous, batch(i), more, checksum=True))
                if not pushed:
                    expected.append((3 + i, Long(399 + i)))
            sock = connection(*frames)
            env = {"cursor1": Long(399)}
            state = wire.ResponseStream()
            for i, step in enumerate(steps):
                state.exchange(sock, 3 + i, step, env)
            self.assertIsNone(state.previous)
            self.assertEqual((state.sent, state.pushed), (len(expected), sum(flags)))
            sent = [c.args[0] for c in sock.sendall.call_args_list]
            actual = [(struct.unpack_from("<i", data, 4)[0], bsoncodec.decode(data[21:])["getMore"])
                      for data in sent]
            self.assertEqual(expected, actual)
            for data in sent:
                self.assertEqual(struct.unpack_from("<I", data, 16)[0], 1 << 16)

    def test_rejects_uncorrelated_duplicate_and_damaged_continuations(self):
        first, second = exhaust.cursor("standalone", False).steps[2:4]
        for bad in (message(6, 3, batch(1)), message(5, 5, batch(1)),
                    message(6, 5, batch(0)), message(6, 5, {"ok": 0}, True),
                    message(6, 5, batch(1), checksum=True)[:-4] + bytes(4)):
            state, env = wire.ResponseStream(), {"cursor1": Long(399)}
            sock = connection(message(5, 3, batch(0), True), bad)
            state.exchange(sock, 3, first, env)
            with self.assertRaises(Violation):
                state.exchange(sock, 4, second, env)
            sock.sendall.assert_called_once()
            self.assertNotIn("cursor3", env)

    def test_final_batch_and_closed_cursor_error_cannot_announce_another_message(self):
        last, closed = exhaust.cursor("standalone", False).steps[5:7]
        for step, body in ((last, batch(3)), (closed, {"ok": 0, "code": 43, "errmsg": "closed"})):
            data = message(11, 9, body, True)
            with self.assertRaisesRegex(Violation, "termination"):
                wire.ResponseStream().exchange(connection(data), 9, step, {"cursor4": Long(402)})

    def test_version_and_wait_are_required_together(self):
        plan, _ = exhaust.greetings("standalone")
        version = {"processId": ObjectId(bytes(12)), "counter": Long(4)}
        hello = {"ok": 1, "topologyVersion": version, "isWritablePrimary": True}
        env = {}
        check(plan.steps[0].expect, hello, env)
        for step in plan.steps[1:3]:
            self.assertEqual(len({"maxAwaitTimeMS", "topologyVersion"}.intersection(step.request)), 1)
            with self.assertRaises(Violation):
                check(step.expect, hello, env)
        for bad in ({"processId": bytes(12)}, {"counter": 4}, {"counter": Long(-1)}):
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, {**hello, "topologyVersion": {**version, **bad}}, {})
        with self.assertRaises(Violation):
            check(plan.steps[-1].expect, {**hello, "topologyVersion": {**version, "counter": Long(5)}}, env)

    def test_streaming_hello_measures_cumulative_time_and_closes_before_reuse(self):
        _, plan = exhaust.greetings("standalone")
        version = {"processId": ObjectId(bytes(12)), "counter": Long(2)}
        body = {"ok": 1, "topologyVersion": version, "isWritablePrimary": True}
        env = {}
        check(plan.steps[0].expect, body, env)
        frames = [message(20 + i, 19 + i if i else 3, body, True) for i in range(3)]
        sock = connection(*frames)
        state = wire.ResponseStream()
        with patch("wire.time.monotonic", side_effect=[0, .200, .201, .300]):
            for i, step in enumerate(plan.steps[2:], 3):
                state.exchange(sock, i, step, env)
        sock.sendall.assert_called_once()
        sock.close.assert_called_once()
        with patch("wire.time.monotonic", side_effect=[0, .010]), self.assertRaisesRegex(Violation, "early"):
            wire.ResponseStream().exchange(connection(frames[0]), 3, plan.steps[2], env)
        with self.assertRaisesRegex(Violation, "flags"):
            wire.ResponseStream().exchange(connection(frames[0]), 3, plan.steps[1], env)

    def test_flag_scope_and_exact_sequence_are_checked_before_execution(self):
        plan = exhaust.cursor("standalone", False)
        with self.assertRaises(Unsupported):
            replace(plan.steps[2], request={"find": "x", "$db": "db"})
        with self.assertRaisesRegex(ValueError, "invalid exhaust sequence"):
            contract.validate([replace(plan, steps=plan.steps[:-3])], contract.rulebook())
        client = next(exhaust.clients())
        invalid, _, valid, _ = client.steps
        with self.assertRaises(Violation):
            check(invalid.expect, {"success": True, "rows": [], "events": []}, {})
        self.assertTrue(valid.request["opts"]["exhaust"])
        self.assertEqual([e["name"] for e in valid.expect.fields["events"]], ["find"] + ["getMore"] * 4)
