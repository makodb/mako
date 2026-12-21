from dataclasses import replace
import unittest

import contract
from mongo80 import owners, partition_batches as mixed
from mongo80.terms import Bag, Violation, check
import run


def item(index):
    return {"code": 11000, "index": index, "errmsg": "duplicate identifier"}


class MixedBatchTests(unittest.TestCase):
    def test_early_error_stops_later_writes_on_both_owners(self):
        for flag in (None, True, False):
            plan = mixed.writes(flag)
            attempted, = [s for s in plan.steps if {"partition.ordered", "partition.unordered"}.intersection(s.rules)]
            expected = [item(5), item(2)] if flag is False else [item(2)]
            reply = {"ok": 1.0, "n": 5 if flag is False else 2, "writeErrors": expected}
            check(attempted.expect, reply, {})
            self.assertEqual(attempted.sequence, "documents" if flag is not None else None)
            for wrong in ([item(0)], expected + [item(3)], expected[:-1]):
                with self.assertRaises(Violation):
                    check(attempted.expect, {**reply, "writeErrors": wrong}, {})
            i = plan.steps.index(attempted)
            for step, keys in zip(plan.steps[i+1:i+3], ((22, -3, 24), (7, 16)), strict=True):
                docs = step.expect.fields["cursor"].fields["firstBatch"]
                observed = {d["_id"] for d in docs}
                self.assertIn(keys[0], observed)
                for key in keys[1:]:
                    self.assertEqual(key in observed, flag is False)

    def test_upsert_positions_counts_and_empty_deletes(self):
        for plan in mixed.histories():
            update, = [s for s in plan.steps if "partition.upserts" in s.rules]
            deleted, = [s for s in plan.steps if "partition.deletes" in s.rules]
            reply = {"ok": 1.0, "n": 5, "nModified": 2,
                     "upserted": [{"index": 1, "_id": 42}, {"index": 4, "_id": 9}]}
            check(update.expect, reply, {})
            for change in ({"n": 3}, {"nModified": 5}, {"upserted": [{"index": 0, "_id": 42}]}):
                with self.assertRaises(Violation):
                    check(update.expect, {**reply, **change}, {})
            check(deleted.expect, {"ok": 1.0, "n": 3}, {})
            with self.assertRaises(Violation):
                check(deleted.expect, {"ok": 1.0, "n": 5}, {})

    def test_one_driver_call_contains_the_full_batch_and_the_original_indices(self):
        for h in mixed.clients():
            call, = [s for s in h.steps if "client.partition_batch" in s.rules]
            fields = call.expect.fields
            self.assertFalse(fields["success"])
            event, = fields["events"]
            ordered = call.request["opts"]["ordered"]
            self.assertEqual(call.request["api"], "mongoc_collection_insert_many")
            self.assertEqual(event["command"].fields["documents"], mixed.documents(ordered))
            result = fields["reply"].fields
            self.assertEqual(result["insertedCount"], 2 if ordered else 5)
            errors = result["writeErrors"]
            if not ordered:
                self.assertIsInstance(errors, Bag)
                errors = errors.members
            self.assertEqual([e.fields["index"].value for e in errors], [2] if ordered else [2, 5])

    def test_each_history_owns_the_cluster_and_rejects_changed_assignment(self):
        groups = list(run.deployments(run.selected("partition-batches", None)))
        self.assertEqual(len(groups), 5)
        for _, (setup, plan) in groups:
            self.assertEqual(setup, owners.bootstrap())
            bad = replace(plan, steps=plan.steps[1:])
            layer = "client" if "api" in plan.steps[0].request else "wire"
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook(), layer)
