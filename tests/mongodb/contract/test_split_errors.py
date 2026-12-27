import unittest
from dataclasses import replace

import run
from mongo80 import bulk_split_errors as b, stable_client
from mongo80.client import ComparedCall


class SplitErrors(unittest.TestCase):
    def test_stop_or_continue_after_first_batch(self):
        for ordered in (True, False):
            _, call, a, c = b.history(ordered, (1,), True).steps
            fields = call.expect.fields
            self.assertEqual(len(fields["events"]), 1 if ordered else 2)
            self.assertEqual(set(fields["exception"]["writeErrors"]), {"1"})
            self.assertEqual(set(fields["result"]["insertResults"]), {"0"} if ordered else {"0", "2", "3"})
            self.assertEqual(a.expect.fields["rows"], [{"_id": 0}] if ordered else [{"_id": 0}, {"_id": 3}])
            self.assertEqual(c.expect.fields["rows"], [{"_id": 1}] if ordered else [{"_id": 1}, {"_id": 2}])

    def test_disagreement_on_local_index_zero_preserves_global_error(self):
        for verbose in (False, True):
            _, call, a, c = b.history(True, (2,), verbose).steps
            self.assertIsInstance(call, ComparedCall)
            self.assertIn("result", call.review.expect.absent)
            self.assertNotIn("result", call.review.expect.fields)
            self.assertEqual(call.expect.fields["result"]["insertedCount"], 2)
            for reply in (call.expect, call.review.expect):
                self.assertEqual(len(reply.fields["events"]), 2)
                self.assertEqual(set(reply.fields["exception"]["writeErrors"]), {"2"})
            self.assertEqual(a.expect.fields["rows"], [{"_id": 0}])
            self.assertEqual(c.expect.fields["rows"], [{"_id": 1}, {"_id": 2}])

    def test_first_and_multiple_errors_and_registered_tail(self):
        _, first, *_ = b.history(True, (0,), True).steps
        self.assertIn("result", first.expect.absent)
        _, _, two, *_ = b.history(False, (1, 2), True).steps
        self.assertEqual(set(two.expect.fields["exception"]["writeErrors"]), {"1", "2"})
        self.assertEqual(set(two.expect.fields["result"]["insertResults"]), {"0", "3"})
        for h in stable_client.ordinary(b.clients()):
            n = len(h.steps) - 2
            self.assertTrue(run.independent_tail(h, n))
            self.assertFalse(run.independent_tail(h, n - 1))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[::-1]), n))
