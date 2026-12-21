from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import gridfs
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class GridTests(unittest.TestCase):
    def setUp(self):
        self.rows = sources.rows("gridfs")
        self.files = gridfs.examples(self.rows)

    def test_extracted_boundaries_and_byte_order(self):
        self.assertEqual([len(f.data) for f in self.files], [0, 1, 3, 4, 5, 8, 1])
        self.assertEqual([len(f.chunks()) for f in self.files], [0, 1, 1, 1, 2, 2, 1])
        for f in self.files:
            chunks = f.chunks()
            self.assertEqual(b"".join(p["data"].data for p in chunks), f.data)
            self.assertEqual([p["n"] for p in chunks], list(range(len(chunks))))
            self.assertTrue(all(p["files_id"] == f.id for p in chunks))
        self.assertEqual(self.files[-1].metadata, {"x": 1})
        self.assertEqual(self.files[4].chunks()[-1]["data"], Binary(bytes.fromhex("55")))
        for size in (False, 0, -1, 1.5):
            with self.assertRaises(Unsupported):
                replace(self.files[-1], size=size).chunks()

    def test_file_id_cannot_select_another_bucket_or_ignore_a_chunk(self):
        plan = gridfs.explicit(self.rows, reopen=True)
        self.assertEqual(sum(step.reopen_before for step in plan.steps), 1)
        lookups = {(s.request["root"], s.request["filemd5"]): s for s in plan.steps if s.command == "filemd5"}
        for f in self.files:
            step = lookups["fs", f.id]
            check(step.expect, {"ok": 1, "md5": f.legacy_digest}, {})
            for invalid in ({"ok": 1}, {"ok": 1, "md5": f.data.hex()}, {"ok": 0, "md5": f.legacy_digest}):
                with self.assertRaises(Violation):
                    check(step.expect, invalid, {})
        f = self.files[4]
        with self.assertRaises(Violation):
            check(lookups["archive", f.id].expect, {"ok": 1, "md5": f.legacy_digest}, {})
        with self.assertRaises(Violation):
            check(lookups["fs", f.id].expect, {"ok": 1, "md5": self.files[3].legacy_digest}, {})

    def test_reverse_physical_order_cannot_satisfy_the_ordered_read(self):
        plan = gridfs.explicit(self.rows)
        file = self.files[5]
        parts = next(s for s in plan.steps if s.request.get("insert") == "fs.chunks").request["documents"]
        reversed_parts = [{k: v for k, v in p.items() if k != "_id"} for p in parts if p["files_id"] == file.id]
        self.assertEqual(reversed_parts, file.chunks()[::-1])
        step = next(s for s in plan.steps if s.request.get("find") == "fs.chunks"
                    and s.request["filter"]["files_id"] == file.id)
        batch = {"id": Long(0), "ns": "grid_legacy.fs.chunks", "firstBatch": reversed_parts}
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 1, "cursor": batch}, {})

    def test_unacknowledged_or_unjournaled_reopen_cannot_claim_recovery(self):
        plan = gridfs.explicit(self.rows, reopen=True)
        index, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        contract.recovery_boundary(plan, index)
        latest = plan.steps[index - 1]
        for wc in ({}, {"w": 1}, {"w": 0, "j": True}, {"w": 1, "j": False}, {"w": True, "j": True}):
            step = replace(latest, request={**latest.request, "writeConcern": wc})
            with self.assertRaisesRegex(ValueError, "recovery boundary"):
                contract.validate([replace(plan, steps=(*plan.steps[:index - 1], step, *plan.steps[index:]))],
                                  contract.rulebook())
        with self.assertRaisesRegex(ValueError, "recovery boundary"):
            contract.recovery_boundary(plan, 0)
