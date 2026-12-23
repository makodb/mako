import unittest

from mongo80 import retry_receipts as rr
from mongo80.terms import Long, Violation, check, ok


class RetryReceipts(unittest.TestCase):
    def test_singular_plural_and_presence(self):
        for expected, field in ((rr.receipt(ok(), [1]), {"retriedStmtIds": [1]}),
                                (rr.receipt(ok(), [1], single=True), {"retriedStmtId": 1}),
                                (rr.receipt(ok(), []), {})):
            check(expected, {"ok": 1, **field}, {})
            for wrong in ({"retriedStmtIds": [1, 2]}, {"retriedStmtId": 2}, {"retriedStmtIds": []},
                          {"retriedStmtId": 1, "retriedStmtIds": [1]}, {"retriedStmtIds": [Long(1)]}):
                with self.assertRaises(Violation):
                    check(expected, {"ok": 1, **wrong}, {})

    def test_bulk_optional_vector_does_not_admit_spurious_replays(self):
        result = rr.receipt(ok(), [], bulk_write=True)
        for value in ({}, {"retriedStmtIds": []}):
            check(result, {"ok": 1, **value}, {})
        for value in ({"retriedStmtIds": [1]}, {"retriedStmtIds": None}, {"retriedStmtId": 1}):
            with self.assertRaises(Violation):
                check(result, {"ok": 1, **value}, {})

    def test_split_and_mixed_retry_differ_in_which_results_count(self):
        for command in rr.WRITES:
            plan = rr.batch(command, True, False, base=True)
            initial, first, second = [s for s in plan.steps if "receipt.split" in s.rules]
            self.assertEqual(initial.request["stmtId"], 1)
            if command == "bulkWrite":
                self.assertEqual(initial.expect.fields["retriedStmtIds"], rr.IfPresent([]))
            else:
                self.assertIn("retriedStmtIds", initial.expect.absent)
            for index, step in enumerate((first, second), 1):
                self.assertEqual(step.request["txnNumber"], initial.request["txnNumber"])
                self.assertEqual(step.expect.fields["retriedStmtIds"], [index])
                self.assertIn("electionId", step.expect.absent)
            mixed = rr.batch(command, False, True).steps[-3]
            self.assertEqual(mixed.request["stmtIds"], [1, 2])
            self.assertEqual(mixed.expect.fields["retriedStmtIds"], [1])
            self.assertEqual(mixed.expect.fields["opTime"].fields["t"], rr.TERM)
            self.assertEqual(mixed.expect.fields["electionId"], rr.ELECTION)

    def test_write_concern_does_not_erase_the_successful_cursor(self):
        step, read = rr.unsatisfiable().steps
        self.assertEqual(step.expect.fields["writeConcernError"].fields["code"], 100)
        self.assertEqual(len(step.expect.fields["cursor"].fields["firstBatch"]), 2)
        self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], rr.ROWS)
