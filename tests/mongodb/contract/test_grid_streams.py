import unittest
from dataclasses import replace

import contract
import driver
from mongo80 import grid_streams as model, gridfs
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def invokes(plan, api):
    return [call for call in plan.steps if call.request["api"] == "mongoc_stream_" + api]


class GridStreamTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix(model.PREFIX): p for p in contract.compile_plans(model.SUITE)}

    def test_borrowed_file_survives_each_cleanup(self):
        self.assertEqual(len(self.plans), 8)
        for key, plan in self.plans.items():
            size, wrap, end = key.split("_")
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            buffered = wrap == "buffered"
            self.assertEqual(len(invokes(plan, "buffered_new")), 2 if buffered else 0)
            self.assertEqual(len(invokes(plan, "gridfs_new")), 2)
            for step in invokes(plan, "get_base_stream"):
                check(step.expect, {"success": True, "events": [], "grid": True, "self": not buffered}, {})
            write, = invokes(plan, "writev")
            names = [e["name"] for e in write.expect.fields["events"]]
            self.assertEqual(names, ["update", "update"] if size == "5" else [])
            dirty, clean = [s for s in plan.steps if "client.grid_files_dispose" in s.rules]
            self.assertEqual(dirty.request["api"], "mongoc_stream_" + end)
            self.assertEqual(clean.request["api"], "mongoc_stream_destroy")
            last, inner, outer = dirty.expect.fields["events"]
            self.assertEqual(inner, outer)
            self.assertEqual(last["command"].fields["updates"][0]["q"]["n"], int(size) // 4)
            check(clean.expect, {"success": True, "events": []}, {})
            for release in (dirty, clean):
                getter = plan.steps[plan.steps.index(release) + 1]
                self.assertEqual(getter.request["api"], "mongoc_gridfs_file_get_id")
            offset = plan.steps.index(dirty)
            check(plan.steps[offset + 2].expect.fields["position"], Long(int(size)), {})
            self.assertEqual(plan.steps[offset + 3].expect.fields["events"], [])

    def test_actual_read_split_and_order_matter(self):
        for key, plan in self.plans.items():
            expected = bytes.fromhex("1122334455")[:int(key[0])]
            write, = invokes(plan, "writev")
            self.assertEqual(write.request["buffers"], [Binary(expected[:1]), Binary(expected[1:])])
            read, = invokes(plan, "readv")
            self.assertEqual(len(read.expect.fields["events"]), 1)
            self.assertEqual(read.request["sizes"], [2, len(expected) - 2])
            check(read.expect.fields["count"], Long(len(expected)), {})
            split = [Binary(expected[:2]), Binary(expected[2:])]
            check(read.expect.fields["buffers"], split, {})
            for bad in (split[::-1], write.request["buffers"], [Binary(expected)]):
                with self.assertRaises(Violation):
                    check(read.expect.fields["buffers"], bad, {})

    def test_poll_requires_invalid_argument_on_a_non_socket(self):
        for plan in self.plans.values():
            self.assertEqual(len(invokes(plan, "poll")), 2)
            for step in invokes(plan, "poll"):
                result = {"success": False, "count": Long(-1), "invalid": True, "events": []}
                check(step.expect, result, {})
                for changes in ({"invalid": False}, {"count": Long(0)}, {"success": True}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**result, **changes}, {})

    def test_return_status_is_distinct_from_file_contents(self):
        with self.assertRaises(Unsupported):
            model.Case("destroy")
        for case in model.CASES:
            plan, replies = case.compile()
            self.assertEqual(len(replies), 5)
            self.assertEqual(replies[-1]["cursor"]["firstBatch"][0]["_id"], gridfs.oid(1))
            self.assertFalse(contract.mandatory_reviews([plan], contract.rulebook()))
            observed, = invokes(plan, case.operation)
            status = 1 if case.release else 0
            result = {"status": status, "success": not case.release, "events": []}
            check(observed.expect, result, {})
            with self.assertRaises(Violation):
                check(observed.expect, {**result, "success": case.release}, {})
            for status in (1 - status, -1, False, True):
                with self.assertRaises(Violation):
                    check(observed.expect, {**result, "status": status}, {})

    def test_modified_wrap_or_cleanup_cannot_enter_an_execution(self):
        plan = self.plans["5_buffered_failed"]
        for name in ("gridfs_new", "buffered_new", "failed", "destroy"):
            missing = invokes(plan, name)[0]
            changed = replace(plan, steps=tuple(s for s in plan.steps if s is not missing))
            with self.assertRaisesRegex(ValueError, "invalid GridFS file handle"):
                contract.validate([changed], contract.rulebook(), "client")
