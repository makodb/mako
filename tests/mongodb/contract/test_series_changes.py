import unittest

from mongo80 import series_changes as change
from mongo80.terms import Long, Millis, Violation, check


class SeriesChangesTests(unittest.TestCase):
    def test_window_only_moves_forward_and_mixed_rejection_is_atomic(self):
        s = change.MutableSeries("catalog")
        s.create(change.META)
        s.window(timeseries={"granularity": "minutes"})
        allowed = s.settings
        self.assertEqual(allowed["timeseries"]["granularity"], "minutes")
        for options in ({"timeseries": {"granularity": "seconds"}},
                        {"timeseries": {"granularity": "hours"}, "expireAfterSeconds": 7200}):
            s.window(**options)
            self.assertEqual(s.settings, allowed)
            with self.assertRaises(Violation):
                check(s.steps[-2].expect, {"ok": 1}, {})
        row = {"name": s.name, "type": "timeseries", "options": {**allowed, "expireAfterSeconds": 7200}}
        cursor = {"ns": "sensors.$cmd.listCollections", "id": Long(0), "firstBatch": [row]}
        with self.assertRaises(Violation):
            check(s.steps[-1].expect, {"ok": 1, "cursor": cursor}, {})

    def test_noop_must_not_report_changes(self):
        s = change.populated("noop")
        s.update({"meta": "west"}, {"$set": {"meta": "west"}})
        step = s.steps[-1]
        check(step.expect, {"ok": 1, "n": 3, "nModified": 0}, {})
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 1, "n": 3, "nModified": 3}, {})

    def test_rejection_requires_failure_and_no_mutation(self):
        tests = [plan for plan in change.histories() if "series.update_reject" in plan.steps[-2].rules]
        self.assertEqual(len(tests), 5)
        for plan in tests:
            expected = plan.steps[-2].expect
            check(expected, {"ok": 0, "code": 1, "errmsg": "invalid"}, {})
            error = {"index": 0, "code": 1, "errmsg": "invalid"}
            item = {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [error]}
            check(expected, item, {})
            for bad in ({"ok": 1, "n": 0, "nModified": 0}, {**item, "n": 1},
                        {**item, "writeErrors": [{**error, "index": 1}]}):
                with self.assertRaises(Violation):
                    check(expected, bad, {})
            self.assertEqual(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"],
                             plan.steps[1].request["documents"])

    def test_driver_checks_the_same_measurements_through_mutations(self):
        steps = change.client().steps
        self.assertEqual([step.command for step in steps],
                         ["create", "insert", "update", "find", "delete", "find", "delete", "find"])
        for count, step in zip((3, 1, 2), steps[2::2], strict=True):
            key = "modifiedCount" if step.command == "update" else "deletedCount"
            self.assertEqual(step.expect.fields["reply"].fields[key], count)
        for times, step in zip(((1, 2, 3, 4), (1, 2, 4), (2,)), steps[3::2], strict=True):
            rows = step.expect.fields["rows"]
            self.assertEqual([row["time"] for row in rows], [Millis(i * 1000) for i in times])
            self.assertTrue(all(row["_id"] == 1 for row in rows))
