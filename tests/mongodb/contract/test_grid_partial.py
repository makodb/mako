import unittest
from dataclasses import replace

import contract
import driver
from mongo80 import grid_partial as model, gridfs
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class PartialTransferTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix(model.PREFIX): p for p in contract.compile_plans(model.SUITE)}

    def test_prefix_read_aborts_only_complete_chunks_and_reuses_the_id(self):
        self.assertEqual(len(self.plans), 8)
        for length in (1, 128, 129, 513, 1025):
            plan = self.plans["read_" + str(length)]
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            start, = [i for i, s in enumerate(plan.steps) if "sourcePrefix" in s.request]
            step, files, chunks = plan.steps[start:start + 3]
            *sent, cleanup = step.expect.fields["events"]
            self.assertEqual(len(sent), length // 128)
            self.assertTrue(all(e["name"] == "insert" for e in sent))
            records = [e["command"].fields["documents"][0].fields for e in sent]
            self.assertEqual([r["n"] for r in records], list(range(length // 128)))
            prefix = step.request["sourcePrefix"]
            self.assertEqual(len(prefix.data), length)
            self.assertEqual(b"".join(r["data"].data for r in records), prefix.data[:length // 128 * 128])
            self.assertEqual(cleanup["name"], "delete")
            remove, = cleanup["command"].fields["deletes"]
            self.assertEqual(remove.fields, {"q": {"files_id": {"$eq": gridfs.oid(77)}}, "limit": 0})
            self.assertEqual(files.expect.fields["rows"], [])
            self.assertEqual(chunks.expect.fields["rows"], [])
            later = [s.request["id"] for s in plan.steps[start + 3:] if "id" in s.request]
            self.assertEqual(later, [gridfs.oid(88), gridfs.oid(77), gridfs.oid(77)])

    def test_prefix_and_ownership_survive_write_errors(self):
        for length in (256, 512, 1024):
            plan = self.plans["write_" + str(length)]
            call, = [s for s in plan.steps if "destinationLimit" in s.request]
            self.assertEqual(call.request["destinationLimit"], length)
            self.assertEqual([e["name"] for e in call.expect.fields["events"]], ["find", "find"])
            data = b"".join(bytes((i + block) % 256 for i in range(256)) for block in range(length // 256))
            result = {**model.seen(data, error=True), "error": {"domain": "gridfs", "kind": "stream", "message": "EIO"}}
            for key, value in result.items():
                check(call.expect.fields[key], value, {})
            self.assertFalse(call.expect.fields["success"])
            for k, v in (("data", Binary(data[:-1])), ("count", Long(length - 1)), ("closed", True),
                         ("destroyed", True), ("ioError", False), ("shortWrite", True)):
                with self.assertRaises(Violation):
                    check(call.expect.fields[k], v, {})

    def test_short_write_does_not_authorize_truncation(self):
        for case in model.CASES:
            plan, replies = case.compile()
            self.assertEqual(len(replies), 2)
            self.assertFalse(contract.mandatory_reviews([plan], contract.rulebook()))
            rows = replies[1]["cursor"]["firstBatch"]
            data = b"".join(row["data"].data for row in rows)
            expected = plan.steps[1].expect.fields
            if case.release:
                truncated = data[:case.first] + data[256:]
                check(expected["data"], Binary(truncated), {})
                self.assertEqual(expected["count"], Long(len(truncated)))
                with self.assertRaises(Violation):
                    check(expected["data"], Binary(data), {})
                continue
            check(expected["data"], Binary(data), {})
            check(expected["shortWrite"], case.first != 0, {})
            self.assertEqual(expected["count"], Long(len(data)))
            if case.first:
                truncated = data[:case.first] + data[256:]
                with self.assertRaises(Violation):
                    check(expected["data"], Binary(truncated), {})
                with self.assertRaises(Violation):
                    check(expected["count"], Long(len(truncated)), {})
        for first in (-1, 5, False):
            with self.assertRaises(Unsupported):
                model.Case(5, first)

    def test_private_peer_and_modified_limits_are_rejected_before_a_run(self):
        plan = self.plans["write_256"]
        steps = tuple(replace(s, request={**s.request, "destinationLimit": 257})
                      if "destinationLimit" in s.request else s for s in plan.steps)
        for invalid in (replace(plan, steps=steps), model.CASES[0].compile()[0]):
            with self.assertRaisesRegex(ValueError, "invalid GridFS partial transfer"):
                contract.validate([invalid], contract.rulebook(), "client")


class BlockDownloadTests(unittest.TestCase):
    def test_exact_lost_interval_and_fresh_handle(self):
        plans = contract.compile_plans("grid-blocks")
        self.assertEqual(len(plans), 2 * len(model.BLOCKS))
        for plan in plans:
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            i, = [i for i, s in enumerate(plan.steps) if "writeOffset" in s.request]
            step = plan.steps[i]
            offset, take = step.request["writeOffset"], step.request["writeCount"]
            expected = step.expect.fields
            public = step.review.expect.fields
            self.assertEqual(step.review.rule, "client.grid_entire_download")
            self.assertEqual([e["name"] for e in expected["events"]], ["find", "find"])
            full = b"".join(s.expect.fields["data"].data for s in plan.steps[i + 1:]
                            if s.request["api"] == "mongoc_stream_read")
            check(public["data"], Binary(full), {})
            self.assertEqual(public["count"], Long(len(full)))
            self.assertEqual(expected["offset"], Long(offset))
            self.assertEqual(expected["offered"], Long(min(256, len(full) - offset)))
            self.assertEqual(expected["shortWrite"], bool(take))
            self.assertTrue(expected["success"])
            for field in ("ioError", "closed", "destroyed"):
                self.assertFalse(expected[field])
                with self.assertRaises(Violation):
                    check(step.review.expect, {**public, field: True}, {})
            if take:
                lost = full[:offset + take] + full[offset + 256:]
                self.assertEqual(expected["count"], Long(len(lost)))
                check(expected["data"], Binary(lost), {})
                with self.assertRaises(Violation):
                    check(step.review.expect, {**public, "data": Binary(lost)}, {})
                with self.assertRaises(Violation):
                    check(expected["data"], Binary(full), {})
            else:
                check(step.review.expect, expected, {})

    def test_must_use_bounded_unchanged_callback(self):
        for args in ((5, 1, 0, 5), (257, 127, 256, 1), (777, 97, -256, 1), (513, 128, 1, 1),
                     (513, 128, 256, False), (1026, 1, 0, 1), (513, 0, 0, 1)):
            with self.assertRaises(Unsupported):
                model.live_block(*args)
        plan = next(p for p in model.block_histories() if p.name.endswith("_256_1"))
        i, = [i for i, s in enumerate(plan.steps) if "writeOffset" in s.request]
        step = plan.steps[i]
        for change in ({"writeCount": True}, {"writeOffset": 256.0}, {"destinationLimit": 256}):
            bad = replace(step, request={**step.request, **change})
            changed = replace(plan, steps=(*plan.steps[:i], bad, *plan.steps[i + 1:]))
            with self.assertRaisesRegex(ValueError, "invalid GridFS partial transfer"):
                contract.validate([changed], contract.rulebook(), "client")
