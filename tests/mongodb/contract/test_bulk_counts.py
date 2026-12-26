import unittest
from dataclasses import replace

import contract
import driver
import run
from mongo80 import bulk_counts as b, stable_client
from mongo80.terms import BulkGenerated, Long, ObjectId, Unsupported, Violation, check


class BulkCounts(unittest.TestCase):
    def test_watchdog_covers_split_and_unsplit_batches_only(self):
        for p in stable_client.ordinary(b.clients()):
            self.assertEqual(driver.command_timeout(p), 300)
            self.assertEqual(driver.command_timeout(replace(p, steps=p.steps[:1])), 10)

    def test_generated_insert_sequence(self):
        x, y = (ObjectId(bytes([i]) * 12) for i in (1, 2))

        def op(k):
            return {"insert": 0, "document": {"_id": k, "a": "b"}}

        check(BulkGenerated(2), [op(x), op(y)], {})
        for bad in ([op(x)], [op(x), op(x)], [op(x), op(2)],
                    [op(x), {**op(y), "insert": False}],
                    [op(x), {"insert": 0, "document": {"a": "b", "_id": y}}]):
            with self.assertRaises(Violation):
                check(BulkGenerated(2), bad, {})
        for size in (True, 0, 100001):
            with self.assertRaises(Unsupported):
                BulkGenerated(size)

    def test_shape_and_operation_linkage(self):
        for p, lengths in zip(b.clients(), ([100000], [100000, 1]), strict=True):
            first, call, count = p.steps
            events = call.expect.fields["events"]
            self.assertEqual([e["command"].fields["ops"].count for e in events], lengths)
            self.assertEqual(first.expect.fields["reply"].fields["maxWriteBatchSize"].value, 100000)
            self.assertEqual(call.expect.fields["result"]["insertedCount"], sum(lengths))
            self.assertEqual(count.expect.fields["reply"].fields["n"].value, sum(lengths))
            bindings = {}
            for event in events:
                check(event["operationId"], Long(4), bindings)
            if len(events) == 2:
                with self.assertRaises(Violation):
                    check(events[-1]["operationId"], Long(5), bindings)

    def test_no_other_repetitions_or_edited_checks(self):
        h = next(stable_client.ordinary(b.clients()))
        s, call, count = h.steps
        changed = replace(call, request={**call.request, "repeatModel": 100001})
        altered = replace(h, steps=(s, changed, count))
        self.assertTrue(run.independent_tail(h, 2))
        self.assertFalse(run.independent_tail(altered, 2))
        with self.assertRaisesRegex(ValueError, "invalid repeated client bulk"):
            contract.validate([altered], contract.rulebook(), "client")
