import unittest
from dataclasses import replace

import driver
from mongo80 import bulk_duplicates as b, stable_client
from mongo80.terms import DuplicateErrors, DuplicateInserts, Long, Unsupported, Violation, check


class BulkDuplicates(unittest.TestCase):
    def test_exact_operation_indexes_except_one_unordered_success(self):
        error = {"code": 11000, "message": "duplicate key", "details": {}}
        valid = {"0": error, "2": {**error, "message": ""}}
        check(DuplicateErrors(3, 1), valid, {})
        for altered in ({"0": error}, {**valid, "1": error}, {"1": error, "3": error},
                        {"0": error, "01": error}, {"1": error, "-1": error},
                        {**valid, "0": {**error, "code": Long(11000)}},
                        {**valid, "0": {**error, "code": 8}}, {**valid, "0": {**error, "message": ""}}):
            with self.assertRaises(Violation):
                check(DuplicateErrors(3, 1), altered, {})
        for n, accepted in ((1, 1), (2, True), (100002, 0)):
            with self.assertRaises(Unsupported):
                DuplicateErrors(n, accepted)

    def test_duplicate_document_and_namespace(self):
        op = {"insert": 0, "document": {"_id": 1}}
        check(DuplicateInserts(2), [op, op], {})
        for altered in ([op], [op, {**op, "insert": 1}], [op, {**op, "document": {"_id": True}}]):
            with self.assertRaises(Violation):
                check(DuplicateInserts(2), altered, {})

    def test_stop_and_partial_count(self):
        for h, expected in zip(stable_client.ordinary(b.clients()), (1, 100001), strict=True):
            _, _, call, read = h.steps
            self.assertTrue(b.registered(h))
            self.assertFalse(b.registered(replace(h, steps=h.steps[:-1])))
            self.assertGreaterEqual(driver.command_timeout(h), 60)
            self.assertEqual(call.expect.fields["exception"]["writeErrors"], DuplicateErrors(expected, 0))
            self.assertEqual(call.expect.fields["events"][0]["command"].fields["ops"].count, 100000)
            self.assertIn("result", call.expect.absent)
            self.assertEqual(read.expect.fields["rows"], [{"_id": 1}])
        failed, = [s for s in b.control().steps if s.command == "bulkWrite"]
        self.assertEqual(failed.expect.fields["result"]["insertedCount"], 1)
        self.assertEqual(failed.expect.fields["exception"].fields["writeErrors"], DuplicateErrors(100000, 1))
