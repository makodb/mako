import unittest

from mongo80 import cursor_metrics as cm
from mongo80.terms import Long, Violation, check


class CursorMetrics(unittest.TestCase):
    def test_next_batch_counters_are_typed_and_per_operation(self):
        wanted = cm.more(True, first=True).steps[-1].expect.fields["cursor"].fields["metrics"]
        fields = {"keysExamined": Long(0), "docsExamined": Long(4), "readingTimeMicros": Long(0),
                  "workingTimeMillis": Long(1), "numInterruptChecks": Long(2), "bytesRead": Long(0),
                  "hasSortStage": False, "usedDisk": False, "fromMultiPlanner": False, "fromPlanCache": False}
        check(wanted, fields, {})
        for bad in ({"docsExamined": Long(5)}, {"docsExamined": 4}, {"usedDisk": True},
                    {"readingTimeMicros": Long(-1)}, {"hasSortStage": 0}, {"fromPlanCache": 1}):
            with self.assertRaises(Violation):
                check(wanted, {**fields, **bad}, {})
        for key in fields:
            with self.assertRaises(Violation):
                check(wanted, {k: v for k, v in fields.items() if k != key}, {})

    def test_unrequested_metrics_are_forbidden(self):
        for op in ("find", "aggregate"):
            for request in (None, False):
                plan = cm.scan(op, "plain", request)
                self.assertIn("metrics", plan.steps[-1].expect.fields["cursor"].absent)
                self.assertIn("metrics", cm.more(request).steps[-1].expect.fields["cursor"].absent)
