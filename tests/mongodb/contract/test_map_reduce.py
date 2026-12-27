import unittest

import contract
from mongo80 import fields, map_reduce as mr
from mongo80.terms import Code, Long, Unsupported, Violation, check


def docs(*pairs):
    return [{"_id": key, "value": value} for key, value in pairs]


class MapReduceTests(unittest.TestCase):
    def test_emission_filtering_and_finalization(self):
        _, direct, twice, limited, empty, read = mr.inline("offline").steps
        check(direct.expect, {"ok": 1, "results": docs((3, 9), (1, 3), (2, 11))}, {})
        check(twice.expect, {"ok": 1, "results": docs((1, 6), (3, 10), (2, 13))}, {})
        check(limited.expect, {"ok": 1, "results": docs((3, 31), (2, 37))}, {})
        check(empty.expect, {"ok": 1, "results": []}, {})
        self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], mr.input_rows())
        for wrong in (docs((1, 19), (2, 37)), docs((2, 33), (3, 27)), docs((3, 31), (3, 31))):
            with self.assertRaises(Violation):
                check(limited.expect, {"ok": 1, "results": wrong}, {})
        with self.assertRaises(Violation):
            check(twice.expect, {"ok": 1, "timing": {}, "results": docs((1, 6), (3, 10), (2, 13))}, {})

    def test_output_state_depends_on_collision_policy(self):
        for action in ("fresh", "replace", "merge", "reduce"):
            result, read, original = mr.write(action).steps[-3:]
            check(result.expect, {"ok": 1, "result": "destination"}, {})
            batch = read.expect.fields["cursor"].fields["firstBatch"]
            wanted = docs((1, 53 if action == "reduce" else 3), (2, 11.0), (3, 9))
            if action in ("merge", "reduce"):
                wanted.extend(docs((9, 12)))
            check(batch, wanted, {})
            with self.assertRaises(Violation):
                check(batch, wanted[:-1], {})
            self.assertEqual(original.expect.fields["cursor"].fields["firstBatch"], mr.input_rows())
        result = mr.write("merge", cross=True).steps[-3]
        with self.assertRaises(Violation):
            check(result.expect, {"ok": 1, "result": "destination"}, {})
        db = result.request["out"]["db"]
        check(result.expect, {"ok": 1, "result": {"db": db, "collection": "destination"}}, {})

    def test_invalid_result_does_not_change_the_destination(self):
        rejected, before, _, accepted, after, _ = mr.validated().steps[-6:]
        check(rejected.expect, {"ok": 0}, {})
        check(accepted.expect, {"ok": 1, "result": "destination"}, {})
        check(before.expect.fields["cursor"].fields["firstBatch"], docs((9, 100)), {})
        check(after.expect.fields["cursor"].fields["firstBatch"], docs((1, 3), (9, 100)), {})

    def test_input_types_and_closed_functions(self):
        for value, valid in ((mr.SUM, True), (Code(mr.SUM), True), (Code(mr.SUM, {}), False), (True, False)):
            self.assertIs(fields.compatible("javascript or string", value), valid)
        for args in ({"mapper": "unmodeled"}, {"reducer": Code("unknown")}, {"limit": 1},
                     {"mapper": mr.SCALE}, {"finalize": True}, {"scope": {"undeclared": 1}},
                     {"query": {"$where": "unknown"}}, {"sort": {"v": 1}}, {"jsMode": 1}):
            with self.assertRaises(Unsupported):
                mr.run(mr.example("bad"), mr.INLINE, **args)

    def test_c_driver_and_persistence(self):
        plans = contract.compile_plans("map-reduce")
        recovery, = [p for p in plans if any(getattr(s, "reopen_before", False) for s in p.steps)]
        flush, read = recovery.steps[-3:-1]
        self.assertEqual(flush.command, "fsync")
        self.assertTrue(read.reopen_before)
        check(read.expect.fields["cursor"].fields["firstBatch"], docs((1, 53), (2, 11), (3, 9), (9, Long(12))), {})
        clients = [p for p in plans if p.name.startswith("driver-")]
        self.assertEqual(len(clients), 2)
        calls = [s for p in clients for s in p.steps if s.command == "mapReduce"]
        self.assertEqual(len(calls), 5)
        for call in calls:
            event, = call.expect.fields["events"]
            check(event["command"], call.request["command"], {})
