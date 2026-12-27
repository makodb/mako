from dataclasses import replace
import struct
import unittest
from unittest.mock import Mock

import bsoncodec
import contract
from mongo80 import boundaries
from mongo80.terms import Long, Unsupported, Violation, check
import wire


class CapacityBoundaryTests(unittest.TestCase):
    def test_exact_document_and_one_byte_delta(self):
        seed, _, change, _, failure, _ = boundaries.document().steps
        initial = seed.request["documents"][0]
        self.assertEqual(len(bsoncodec.encode(initial)), 16_777_216)
        for step, size in ((change, 16_777_216), (failure, 16_777_217)):
            candidate = {**initial, **step.request["updates"][0]["u"]["$set"]}
            self.assertEqual(len(bsoncodec.encode(candidate)), size)
        error = {"index": 0, "code": 1, "errmsg": "size"}
        result = {"ok": 1, "nModified": 0, "writeErrors": [error]}
        check(failure.expect, result, {})
        for bad in ({"nModified": 1}, {"writeErrors": [{**error, "index": 1}]}, {"writeErrors": []}):
            with self.assertRaises(Violation):
                check(failure.expect, {**result, **bad}, {})

    def test_dotted_change_visits_each_container_once(self):
        for mixed in (False, True):
            seed, _, update, after, overflow, final = boundaries.depth(mixed).steps
            (path, value), = update.request["updates"][0]["u"]["$set"].items()
            current = seed.request["documents"][0]
            parts = path.split(".")
            self.assertEqual(len(parts), 100)
            self.assertEqual("0" in parts, mixed)
            for key in parts:
                current = current[int(key)] if isinstance(current, list) else current[key]
            self.assertEqual((current, value), (1, 2))
            self.assertEqual(overflow.request["updates"][0]["u"]["$set"], {path: {"extra": 1}})
            self.assertEqual(after.expect, final.review.expect)
            self.assertNotEqual(after.expect, final.expect)
            over = boundaries.depth(mixed, 2)
            self.assertEqual(over.steps[4].request["updates"][0]["u"]["$set"], {path: {"extra": {"v": 1}}})
            self.assertEqual(over.steps[3].expect, over.steps[5].review.expect)
            self.assertEqual(overflow.review.rule, "capacity.depth_root")
            self.assertEqual(over.steps[4].review.rule, "capacity.depth_excess")
            check(overflow.expect, {"ok": 1, "n": 1, "nModified": 1}, {})
            with self.assertRaises(Violation):
                check(overflow.review.expect, {"ok": 1, "n": 1, "nModified": 1}, {})

    def test_manual_depth_comparison_checks_both_the_error_and_the_prefix(self):
        for mixed in (True, False):
            write, read = boundaries.insert_depth(mixed).steps
            current = write.request["documents"][1]
            depth = 0
            while isinstance(current, (dict, list)):
                depth += 1
                current = current[0] if isinstance(current, list) else current["v"]
            self.assertEqual((depth, current), (102, 1))
            error = {"index": 1, "code": 15, "errmsg": "depth"}
            result = {"ok": 1, "n": 1, "writeErrors": [error]}
            check(write.review.expect, result, {})
            check(write.expect, {"ok": 1, "n": 3}, {})
            with self.assertRaises(Violation):
                check(write.expect, result, {})
            for bad in ({"n": 0}, {"n": 2}, {"writeErrors": [{**error, "index": 0}]}):
                with self.assertRaises(Violation):
                    check(write.review.expect, {**result, **bad}, {})
            for values in ([], [{"_id": 0}, {"_id": 2}]):
                with self.assertRaises(Violation):
                    check(read.review.expect, {"ok": 1, "cursor": {"id": Long(0), "ns": "capacity." + read.request["find"],
                                                            "firstBatch": values}}, {})

    def test_storage_limit_counts_nonempty_containers_and_checks_actual_readback(self):
        depth = boundaries.stored_depth
        self.assertEqual(depth({"v": {}}), 1)
        self.assertEqual(depth({"v": []}), 1)
        self.assertEqual(depth({"v": [{}, 1]}), 2)
        for profile, n in (("standalone", 180), ("depth-minimum", 1), ("depth-hundred", 100)):
            for mixed in (True, False):
                for empty in (True, False):
                    setting, insert, read = boundaries.insert_limit(mixed, profile, empty).steps
                    check(setting.expect, {"ok": 1, "maxBSONDepth": n + 20}, {})
                    with self.assertRaises(Violation):
                        check(setting.expect, {"ok": 1, "maxBSONDepth": n}, {})
                    a, b, suffix = insert.request["documents"]
                    self.assertEqual([depth(a), depth(b)], [n, n + 1])
                    failure = {"ok": 1, "n": 1, "writeErrors": [{"index": 1, "code": 15, "errmsg": "depth"}]}
                    check(insert.expect, failure, {})
                    with self.assertRaises(Violation):
                        check(insert.expect, {**failure, "writeErrors": [{"index": 1, "code": 2, "errmsg": "x"}]}, {})
                    cursor = {"id": Long(0), "ns": "capacity." + read.request["find"], "firstBatch": [a]}
                    check(read.expect, {"ok": 1, "cursor": cursor}, {})
                    with self.assertRaises(Violation):
                        check(read.expect, {"ok": 1, "cursor": {**cursor, "firstBatch": [a, suffix]}}, {})

    def test_wire_adapter_handles_the_stored_depth_inside_a_command_envelope(self):
        for mixed in (False, True):
            doc = {"cursor": {"firstBatch": [boundaries.embedded(mixed, 179, 5)]}}
            self.assertEqual(bsoncodec.Reader(bsoncodec.encode(doc)).document(), doc)
        over = boundaries.embedded(False, 201, 1)
        with self.assertRaisesRegex(ValueError, "adapter depth"):
            bsoncodec.Reader(bsoncodec.encode(over)).document()

    def test_repeated_sequence_is_a_single_complete_message(self):
        for count in (100_000, 100_001):
            step, _ = boundaries.batch(count).steps
            socket = Mock()
            wire.dispatch(socket, 17, step, {})
            socket.sendall.assert_called_once()
            data = socket.sendall.call_args.args[0]
            self.assertEqual(struct.unpack_from("<iiiiI", data), (len(data), 17, 0, 2013, 0))
            self.assertLess(len(data), wire.MAX_FRAME)
            read = bsoncodec.Reader(data[21:])
            self.assertNotIn("documents", read.document())
            self.assertEqual(read.take(1), b"\x01")
            self.assertEqual(read.end - read.pos, read.number("i"))
            self.assertEqual(read.cstring("sequence"), "documents")
            self.assertEqual([read.document(), read.document()], [{"_id": 1}, {"_id": 1}])
            last = bsoncodec.encode({"_id": 2})
            self.assertEqual(read.take(read.end - read.pos), last * (count - 2))

    def test_empty_containers_and_final_replacement_are_counted(self):
        def length(row):
            result = 0
            while isinstance(row, (dict, list)):
                result += 1
                if not row:
                    break
                row = row[0] if isinstance(row, list) else row["v"]
            return result

        for mixed in (True, False):
            write, _ = boundaries.insert_depth(mixed, empty=True).steps
            docs = write.request["documents"]
            self.assertEqual([length(d) for d in docs[:2]], [100, 101])
            self.assertEqual([d["_id"] for d in docs], [0, 1, 2])
        for pipeline in (True, False):
            _, update, read, overflow, final = boundaries.replacement_depth(pipeline).steps
            self.assertEqual(read.expect, final.review.expect)
            self.assertNotEqual(read.expect, final.expect)
            for step, count in ((update, 100), (overflow, 102)):
                spec = step.request["updates"][0]["u"]
                self.assertEqual(length(spec[0]["$replaceWith"]["$literal"] if pipeline else spec), count)
            accepted = {"ok": 1, "n": 1, "nModified": 1}
            check(overflow.expect, accepted, {})
            with self.assertRaises(Violation):
                check(overflow.review.expect, accepted, {})
            for limit in (100, 180):
                _, _, update, read, overflow, final = boundaries.replacement_depth(pipeline, limit=limit).steps
                self.assertEqual(read, final)
                with self.assertRaises(Violation):
                    check(overflow.expect, accepted, {})
                check(overflow.expect, {"ok": 1, "n": 0, "nModified": 0,
                                        "writeErrors": [{"index": 0, "code": 15, "errmsg": "depth"}]}, {})
                for step, count in ((update, limit), (overflow, limit + 1)):
                    spec = step.request["updates"][0]["u"]
                    self.assertEqual(length(spec[0]["$replaceWith"]["$literal"] if pipeline else spec), count)

    def test_large_count_requires_exact_postcondition(self):
        plan = boundaries.batch(100_000)
        first, read = plan.steps
        with self.assertRaises(Unsupported):
            replace(first, count=1_000_000_000)
        with self.assertRaisesRegex(ValueError, "capacity history"):
            contract.validate([replace(plan, steps=(replace(first, count=100_001), read))], contract.rulebook())
        with self.assertRaises(Violation):
            check(boundaries.batch(100_001).steps[0].expect, {"ok": 1, "n": 1}, {})
