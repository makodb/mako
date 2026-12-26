"""Keep both well-typed limits separate from interpretations of the binary input."""

from dataclasses import replace
import unittest

from mongo80 import stable_client, write_boundaries, write_option_pairs as writes
from mongo80.terms import Binary, Long, Violation, check, same_pattern


class UniqueDeleteTests(unittest.TestCase):
    def test_legal_limits_agree_on_exactly_one_match(self):
        for sequence in (False, True):
            for n in (0, 1):
                _, first, before, second, after = write_boundaries.unique(n, driver=False, sequence=sequence).steps
                self.assertTrue(same_pattern(before, after))
                for op, limit, count in ((first, n, 1), (second, 1, 0)):
                    self.assertEqual(op.request["deletes"], [{"q": {"_id": 1}, "limit": limit}])
                    self.assertEqual(op.sequence, "deletes" if sequence else None)
                    check(op.expect, {"ok": 1, "n": count}, {})
                    with self.assertRaises(Violation):
                        check(op.expect, {"ok": 1, "n": 1 - count}, {})

    def test_each_prediction_has_its_own_effect(self):
        plan, = (p for p in writes.histories(driver=False) if p.name.endswith("deletes_limit"))
        _, trial, read, control, final = plan.steps
        self.assertEqual(trial.request["deletes"][0]["limit"], Binary(b"wrong"))

        def rows(documents):
            return {"ok": 1, "cursor": {"ns": "contract." + read.request["find"], "firstBatch": documents,
                                        "id": Long(0)}}

        for step, value in ((trial, {"ok": 1, "n": 1}), (read, rows(writes.ROWS[1:])),
                            (control, {"ok": 1, "n": 0})):
            with self.assertRaises(Violation):
                check(step.expect, value, {})
            check(step.review.expect, value, {})
        for invalid in (rows(writes.ROWS), rows(writes.ROWS[:1]), rows([])):
            with self.assertRaises(Violation):
                check(read.review.expect, invalid, {})
        with self.assertRaises(Violation):
            check(trial.review.expect, {"ok": 1, "n": 1, "writeErrors": [{}]}, {})
        self.assertIsNone(final.review)
        self.assertTrue(same_pattern(final.expect, read.review.expect))

    def test_call_events_preserve_binary_and_api_omission(self):
        plans = stable_client.ordinary(writes.histories(driver=True))
        plan, = (p for p in plans if p.name.endswith("deletes_limit"))
        for call in plan.steps[1:4]:
            self.assertTrue(same_pattern(call.review.expect.fields["events"], call.expect.fields["events"]))
            self.assertTrue(call.review.expect.fields["success"])
        event = plan.steps[1].review.expect.fields["events"][0]["command"]
        self.assertIn("apiVersion", event.absent)
        self.assertEqual(event.fields["deletes"][0]["limit"], Binary(b"wrong"))

    def test_projection_requires_single_id_and_exact_types(self):
        plan = writes.history("delete", "deletes[].limit", driver=False)
        for query in ({"_id": True}, {"k": 9}, {}, {"_id": 4}):
            trial = plan.steps[1]
            bad = replace(trial, request={**trial.request, "deletes": [{"q": query, "limit": Binary(b"wrong")}]})
            with self.assertRaises(ValueError):
                writes.delete_effects(replace(plan, steps=(plan.steps[0], bad, *plan.steps[2:])), driver=False)
