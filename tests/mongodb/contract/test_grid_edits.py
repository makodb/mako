import unittest

import contract
import driver
from mongo80 import grid_edits as model, gridfs
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class GridEditTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix(model.PREFIX): p for p in contract.compile_plans(model.SUITE)}

    def test_position_and_end_can_differ(self):
        eight = bytes.fromhex("1122334455667788")
        expected = {
            "interior": (3, b"\x11ab" + eight[3:]),
            "overlap": (6, eight[:3] + b"abc" + eight[6:]),
            "tail": (7, eight[:4] + b"abc"),
            "append": (12, eight + b"abcd"),
            "short_gap": (7, eight[:5] + b"\0x"),
            "boundary": (11, eight[:5] + b"\0\0\0abc"),
            "full_gap": (16, eight + bytes(4) + b"abcd"),
            "several": (19, eight[:5] + bytes(8) + b"abcdef"),
        }
        self.assertEqual(self.plans.keys(), expected.keys())
        for label, (offset, data) in expected.items():
            p = self.plans[label]
            self.assertEqual(len(list(driver.inputs(p))), len(p.steps))
            edited, = [i for i, s in enumerate(p.steps) if "client.grid_files_edit" in s.rules]
            call, tell, size, save = p.steps[edited:edited + 4]
            self.assertEqual(call.expect.fields["count"], Long(len(model.EDITS[label][2])))
            self.assertEqual(tell.expect.fields["position"], Long(offset))
            self.assertEqual(size.expect.fields["value"], Long(len(data)))
            page, inner, outer = [e["command"].fields["updates"][0] for e in save.expect.fields["events"]]
            self.assertEqual(page["q"]["n"], (offset - 1) // 4)
            self.assertEqual(inner, outer)
            self.assertEqual(inner["u"]["$set"]["length"], Long(len(data)))
            read, = [s for s in p.steps if "client.grid_files_edited" in s.rules]
            check(read.expect.fields["data"], Binary(data), {})
            with self.assertRaises(Violation):
                check(read.expect.fields["data"], Binary(data[:-1]), {})

    def test_preexisting_chunks_never_change_identity(self):
        plan = self.plans["several"]
        before, after = [s.expect.fields["rows"] for s in plan.steps if "client.grid_files_identity" in s.rules]
        rows = [{**row, "_id": gridfs.oid(101 + i)} for i, row in enumerate(after)]
        env = {}
        check(before, [{**row, "_id": rows[i]["_id"]} for i, row in enumerate(before)], env)
        check(after, rows, env.copy())
        self.assertEqual(len(rows), 5)
        for index, change in ((0, {"_id": gridfs.oid(88)}), (2, {"_id": rows[1]["_id"]}),
                              (2, {"data": Binary(b"\0\1\0\0")}), (3, {"n": 2})):
            wrong = list(rows)
            wrong[index] = {**wrong[index], **change}
            with self.assertRaises(Violation):
                check(after, wrong, env.copy())

    def test_gap_is_invisible_before_the_write_and_payload_is_bounded(self):
        for label in ("short_gap", "boundary", "full_gap", "several"):
            p = self.plans[label]
            read, write = [s for s in p.steps if "client.grid_files_gap" in s.rules]
            self.assertEqual(read.expect.fields["events"], [])
            self.assertEqual(read.expect.fields["count"], Long(0))
            self.assertEqual(write.request["api"], "mongoc_gridfs_file_writev")
        file = gridfs.File(gridfs.oid(1), "f", b"a", 4, None)
        for offset, data in [(-1, b"x"), (True, b"x"), (4, b""), (254, b"abc"), (0, "abc")]:
            with self.assertRaises(Unsupported):
                model.write(file, offset, data)
