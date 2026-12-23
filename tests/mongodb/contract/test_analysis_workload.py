from dataclasses import replace
import unittest

import contract
from mongo80 import analysis_workload as aw
from mongo80.terms import Long, Violation, check


class AnalysisWorkload(unittest.TestCase):
    def test_all_samples_precede_the_measurement(self):
        plan = aw.measured()
        ids = set()
        for step in plan.steps:
            if aw.marks.WAIT in step.rules:
                row, = step.expect.fields["cursor"].fields["firstBatch"]
                ids.add(row.fields["_id"])
            if step.command == "analyzeShardKey":
                self.assertEqual(len(ids), 8)
        changed = tuple(s for s in plan.steps if aw.marks.WAIT not in s.rules)
        # Retain other markers so schedule validation still applies.
        skip = next(s for s in plan.steps if aw.marks.WAIT in s.rules)
        altered = replace(plan, steps=tuple(s for s in plan.steps if s is not skip))
        with self.assertRaisesRegex(ValueError, "collection method history"):
            contract.validate([altered], contract.rulebook())
        self.assertEqual(len(changed), len(plan.steps) - 8)

    def test_distribution_is_ordered_and_typed(self):
        for read in (True, False):
            fields = aw.distribution(read).fields
            ranges = fields["numReadsByRange" if read else "numWritesByRange"]
            self.assertEqual(len(ranges), 100)
            self.assertEqual(sum(ranges), 202)
            for start in ([Long(2), Long(3)], [3, Long(2)]):
                with self.assertRaises(Violation):
                    check(ranges, start + ranges[2:], {})
            self.assertEqual(fields["sampleSize"]["total"], Long(4))
            self.assertEqual(sum(v for k, v in fields.items() if k.startswith("percentageOf")
                                 and k.endswith(("Reads", "Writes"))), 100.)

    def test_correlation_requires_the_record_order(self):
        for reverse in (False, True):
            output = aw.ordered(reverse).steps[1].expect.fields["keyCharacteristics"]
            order = output.fields["monotonicity"]
            with self.assertRaises(Violation):
                check(order, {"type": "monotonic", "recordIdCorrelationCoefficient": 1. if reverse else -1.}, {})
