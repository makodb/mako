import unittest

from mongo80 import participant_options as p
from mongo80.terms import Violation, check


class ParticipantOptions(unittest.TestCase):
    def test_participant_progress_and_public_boundary(self):
        plan = p.read_only()
        first, write, later = [s for s in plan.steps if "participant.read_only" in s.rules]
        self.assertTrue(all(s.on_member for s in (first, write, later)))
        self.assertEqual([s.expect.fields["readOnly"] for s in (first, write, later)], [True, False, False])
        check(write.expect, {"ok": 1, "n": 1, "readOnly": False}, {})
        for altered in ({"readOnly": True}, {"additionalParticipants": [{"shardId": "remote"}]}):
            with self.assertRaises(Violation):
                check(write.expect, {"ok": 1, "n": 1, "readOnly": False, **altered}, {})
        public = plan.steps[-2]
        self.assertFalse(public.on_member)
        self.assertIn("readOnly", public.expect.absent)

    def test_stale_write_cannot_replace_a_committed_retry(self):
        plan = p.attempt(1, True)
        stale = [s for s in plan.steps if "participant.earlier" in s.rules]
        self.assertEqual([s.command for s in stale], ["insert", "commitTransaction", "commitTransaction"])
        for step in stale:
            self.assertEqual(step.request[p.COUNTER], 0)
            doc = {"ok": 0, "code": 356, "codeName": "TxnRetryCounterTooOld", "errmsg": "stale"}
            check(step.expect, {**doc, p.COUNTER: 1}, {})
            with self.assertRaises(Violation):
                check(step.expect, doc, {})

    def test_persistence_distinguishes_zero_from_absence(self):
        for count in (0, 1):
            ledger, log = p.receipts(count)
            for step in (ledger, log):
                row, = step.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(p.COUNTER in row.absent, count == 0)
                with self.assertRaises(Violation):
                    check(row, {**row.fields, p.COUNTER: 0}, {})

    def test_read_concern_is_repeated_only_on_continuation(self):
        steps = {s.command: s for s in p.resume_cursor().steps}
        first = steps["aggregate"].request
        next_batch = steps["getMore"].request
        self.assertTrue(first["startTransaction"])
        self.assertNotIn("startTransaction", next_batch)
        self.assertTrue(next_batch[p.CONTINUE])
        self.assertEqual(first["readConcern"], next_batch["readConcern"])
        self.assertEqual(next_batch["getMore"].name, steps["aggregate"].expect.fields["cursor"].fields["id"].name)
