import unittest

from mongo80 import split_aggregates as split
from mongo80.terms import Long, Violation, check


class SplitAggregates(unittest.TestCase):
    def test_broadcast_statement_control(self):
        plan, = (p for p in split.histories() if p.name == "split_broadcast")
        step, = [s for s in plan.steps if s.request.get("stmtId") == {}]
        valid = plan.steps[-1]
        self.assertEqual(step.request, {**valid.request, "stmtId": {}})
        self.assertEqual(step.expect.fields["code"].value, 14)
        self.assertEqual(valid.expect.fields["cursor"].fields["firstBatch"], [split.DOC])

    def test_typed_correction_count_and_decimal(self):
        plan = split.partial("forceClassicEngine")
        means = [s for s in plan.steps if "split.avg" in s.rules]
        self.assertEqual(len(means), 7)
        state = means[2].expect.fields["cursor"].fields["firstBatch"][0]["o"]
        response = {"count": Long(3), "ps": [18, float(2 ** 63), 1.0]}
        check(state, response, {})
        for delta in ({"count": 3}, {"ps": [1, float(2 ** 63), 1.0]},
                      {"ps": [18, float(2 ** 63), 0.0]}, {"ps": [18, float(2 ** 63), 1]}):
            with self.assertRaises(Violation):
                check(state, {**response, **delta}, {})
        decimal = means[4].expect.fields["cursor"].fields["firstBatch"][0]["o"]
        with self.assertRaises(Violation):
            check(decimal, {**decimal, "ps": decimal["ps"][:-1]}, {})

    def test_reject_finite_correction_on_overflow(self):
        inputs, state = list(split.vectors())[5]
        self.assertEqual(len(inputs), 2)
        check(state, [1, float("inf"), float("nan")], {})
        with self.assertRaises(Violation):
            check(state, [1, float("inf"), 0.], {})

    def test_no_internal_claim_is_sent_in_ordinary_control(self):
        ordinary = split.routed("local", {split.ORIGIN: False, split.MERGE: False}, None)
        self.assertEqual(ordinary.profile, split.replica.ROUTER)
        self.assertFalse(any(s.command == "hello" for s in ordinary.steps))
