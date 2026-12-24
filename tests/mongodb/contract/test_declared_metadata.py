"""Only the selected declaration changes. Valid reads reuse the original bindings."""

import unittest

from mongo80 import declared_metadata as cases, request_metadata as shared
from mongo80.terms import Binary, IfPresent, Number, Ref, same_pattern
import release_inputs


class MetadataDeclarations(unittest.TestCase):
    def test_each_clock_control_keeps_the_exact_original_server_values(self):
        for path, plan in zip(cases.CLOCK, cases.clocks(), strict=True):
            seed, bad, plain, read = plan.steps
            initial, valid = shared.clocks("replica", db=plan.name).steps
            self.assertTrue(same_pattern(seed, initial) and same_pattern(read, valid))
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertNotIn("$clusterTime", plain.request)
            value, = release_inputs.occurrences(bad.request, path)
            self.assertEqual(value, "wrong" if path.endswith(".hash") else Binary(b"wrong"))
            self.assertEqual(read.request["readConcern"]["afterClusterTime"], Ref("op"))
            self.assertEqual(read.request["$clusterTime"]["signature"]["hash"].name, "hash")

    def test_getmore_rejection_keeps_the_same_handle_and_committed_optime(self):
        for command, plan in zip(("find", "getMore"), cases.terms(), strict=True):
            steps = list(plan.steps)
            bad = steps.pop(3 if command == "find" else 4)
            valid = next(s for s in steps if s.command == command)
            self.assertEqual(bad.request, {**valid.request, "term": Binary(b"wrong")})
            self.assertTrue(same_pattern(tuple(steps), shared.await_data(db=plan.name).steps))
            self.assertFalse(cases.independent(plan, 4))

    def test_commit_error_preserves_live_cursor_and_unread_suffix(self):
        plan = cases.commit_position()
        steps = list(plan.steps)
        bad = steps.pop(4)
        self.assertEqual(bad.request, {**steps[4].request, cases.COMMIT: Binary(b"wrong")})
        self.assertEqual(bad.expect.fields["ok"], Number(0))
        self.assertTrue(same_pattern(tuple(steps), shared.await_data(db=plan.name).steps))
        self.assertFalse(cases.independent(plan, 5))

    def test_read_time_uses_the_majority_commit_point_from_this_history(self):
        for key, plan in zip(cases.READ_TIMES, cases.read_times(), strict=True):
            seed, status, bad, valid, plain = plan.steps
            self.assertTrue(same_pattern(status, shared.status()))
            self.assertEqual(seed.request["writeConcern"], {"w": "majority"})
            concern = valid.request["readConcern"]
            time = shared.OP_TIME if key == "afterOpTime" else shared.COMMITTED
            self.assertEqual(concern, {"level": "snapshot" if key == "atClusterTime" else "majority", key: time})
            self.assertEqual(bad.request, {**valid.request, "readConcern": {**concern, key: Binary(b"wrong")}})
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            for step in (valid, plain):
                self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], shared.ROWS)
            if key == "atClusterTime":
                stamp = valid.expect.fields["cursor"].fields["atClusterTime"]
                self.assertTrue(same_pattern(stamp, IfPresent(time)))
            self.assertFalse(cases.independent(plan, 2))
            self.assertTrue(cases.independent(plan, 3))

    def test_replica_command_inputs_and_complete_control_rows(self):
        raw = list(cases.histories(driver=False))
        monitored = list(cases.histories(driver=True))
        self.assertEqual((len(raw), len(monitored)), (15, 3))
        for plan, client in zip(raw[:3], monitored, strict=True):
            self.assertEqual(client.name, "driver-" + plan.name)
            for step, call in zip(plan.steps, client.steps, strict=True):
                body = dict(step.request)
                del body["$db"]
                self.assertEqual(body, call.request["command"])
            self.assertEqual(plan.steps[2].expect.fields["cursor"].fields["firstBatch"], shared.ROWS)
        hedge = cases.hedge()
        self.assertEqual(hedge.steps[1].request["$readPreference"]["hedge"]["enabled"], Binary(b"wrong"))
        self.assertEqual(hedge.steps[2].expect.fields["n"], Number(2, True))
