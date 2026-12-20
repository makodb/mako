import unittest

import contract
import bsoncodec
from mongo80.histories import seed
from mongo80.snapshot import Snapshots, majority
from mongo80.terms import Kind, Long, Millis, Ref, Timestamp, Unsupported, Violation, check
import run


class SnapshotTests(unittest.TestCase):
    def test_timestamp_preserves_both_unsigned_parts(self):
        stamp = Timestamp((0xfedcba98 << 32) | 0x76543210)
        self.assertEqual(bsoncodec.element(stamp), (17, bytes.fromhex("1032547698badcfe")))
        self.assertEqual(bsoncodec.decode(bsoncodec.encode({"t": stamp})), {"t": stamp})
        for invalid in (-1, 2**64, 1.0, True, Long(1)):
            with self.assertRaises(Unsupported):
                Timestamp(invalid)
        for wrong in (Long(1), Millis(1), 1, Timestamp(0)):
            with self.assertRaises(Violation):
                check(Kind.LOGICAL_TIME, wrong, {})

    def test_snapshot_is_a_frozen_view_and_rejects_unissued_times(self):
        m = Snapshots("domain")
        reader = m.start()
        c = m.collection
        majority(m.model, {"insert": c, "documents": seed()})
        for cmd, at in (("find", Ref("unknown")), ("update", None)):
            with self.assertRaises(Unsupported):
                m.read(cmd, reader, at)
        first = m.read("find", reader)
        majority(m.model, {"delete": c, "deletes": [{"q": {"_id": 1}, "limit": 1}]})
        m.read("aggregate", reader, first)
        end = m.model.steps[-1]
        self.assertEqual(end.request["readConcern"], {"level": "snapshot", "atClusterTime": first})
        expected = end.expect.fields["cursor"].fields["firstBatch"]
        ordered = sorted(seed(), key=lambda d: d["_id"])
        check(expected, ordered, {})
        with self.assertRaises(Violation):
            check(expected, ordered[1:], {})
        self.assertNotIn(1, m.model.state.data)

    def test_cursor_and_distinct_bind_time_at_the_documented_location(self):
        stamp = Timestamp(2**32 + 3)
        for plan in contract.compile_plans("snapshot"):
            for step in plan.steps:
                if "snapshot.select" not in step.rules:
                    continue
                fields = step.expect.fields
                if step.command == "distinct":
                    self.assertNotIn("cursor", fields)
                    valid = {"ok": 1, "values": fields["values"].members}
                else:
                    self.assertNotIn("atClusterTime", fields)
                    fields = fields["cursor"].fields
                    valid = {k: v for k, v in fields.items() if k != "atClusterTime"}
                predicate = step.expect if step.command == "distinct" else step.expect.fields["cursor"]
                env = {}
                with self.assertRaises(Violation):
                    check(predicate, {**valid, "atClusterTime": Long(7)}, env)
                self.assertFalse(env)
                check(predicate, {**valid, "atClusterTime": stamp}, env)
                self.assertEqual(list(env.values()), [stamp])

    def test_client_pins_time_and_omits_read_concern_on_continuations(self):
        plan = run.selected("snapshot", "driver-snapshot_find")[-1]
        reads = [s for s in plan.steps if "client.snapshot_read" in s.rules]
        self.assertEqual(len(reads), 3)
        for index, step in enumerate(reads):
            first, *more = step.expect.fields["events"]
            rc = first["command"].fields["readConcern"]
            if index == 0:
                self.assertEqual(rc, {"level": "snapshot"})
            else:
                with self.assertRaises(Violation):
                    check(rc, {"level": "snapshot", "atClusterTime": Timestamp(5)}, {"pinned": Timestamp(4)})
            self.assertTrue(more)
            for event in more:
                self.assertIn("readConcern", event["command"].absent)
        self.assertEqual(reads[0].expect.fields["rows"], reads[-1].expect.fields["rows"])
        self.assertNotEqual(reads[0].expect.fields["rows"], plan.steps[-1].expect.fields["rows"])
