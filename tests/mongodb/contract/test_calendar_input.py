from dataclasses import replace
import unittest

from mongo80 import calendar_input as m, stable_client
from mongo80.terms import Millis, Unsupported, Violation, check, same_pattern
import run


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class CalendarInput(unittest.TestCase):
    def test_padded_and_incomplete_controls_keep_distinct_answers(self):
        for plan in list(m.histories())[:3]:
            query = plan.steps[1]
            rows = batch(query)
            shorthand = batch(query.review)
            self.assertEqual(len(rows), len(m.YEARS))
            for year, row, alternate in zip(m.YEARS, rows, shorthand, strict=True):
                self.assertEqual(row["incomplete"], row["_id"])
                self.assertIsInstance(row["iso"], Millis)
                self.assertIsInstance(row["full"], Millis)
                self.assertEqual(row["raw"], row["full"] if len(year) == 4 else row["_id"])
                self.assertEqual(alternate, {**row, "raw": row["full"]})
            check(rows, list(rows), {})
            with self.assertRaises(Violation):
                check(rows, shorthand, {})
            with self.assertRaises(Violation):
                check(shorthand, [{**row, "incomplete": row["full"]} for row in shorthand], {})

    def test_utc_designations_and_nonzero_offsets(self):
        plans = list(m.histories())[3:]
        self.assertEqual(len(plans), 12)
        for plan, shift in zip(plans, [0] * 9 + [285, -330, 180], strict=True):
            query = plan.steps[1]
            rows = batch(query)
            self.assertEqual(rows[0]["full"], Millis(-1))
            self.assertEqual(rows[1]["full"], Millis(0))
            for row in rows:
                self.assertEqual(row["raw"], row["_id"])
                self.assertEqual(row["adjusted"].value, row["full"].value - shift * 60000)
            if shift:
                self.assertIsNone(query.review)
                with self.assertRaises(Unsupported):
                    m.alternatives(rows, "zone")
            else:
                self.assertEqual(batch(query.review), [{**row, "raw": row["full"]} for row in rows])

    def test_separate_monitor_events_and_unchanged_inputs(self):
        for raw, driver in zip(m.histories(), stable_client.ordinary(m.clients()), strict=True):
            q, c = raw.steps[1], driver.steps[1]
            self.assertTrue(same_pattern(batch(q), c.expect.fields["rows"]))
            if q.review:
                self.assertTrue(same_pattern(batch(q.review), c.review.expect.fields["rows"]))
                self.assertTrue(same_pattern(c.expect.fields["events"], c.review.expect.fields["events"]))
            for plan in (raw, driver):
                self.assertTrue(run.independent_tail(plan, 2))
                self.assertFalse(run.independent_tail(plan, 1))
                self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps + plan.steps[-1:]), 2))
