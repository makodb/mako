import unittest

from mongo80 import supplied as su, writes
from mongo80.terms import Unsupported, Violation, check


class Supplied(unittest.TestCase):
    def test_insert_and_two_matches(self):
        for bulk in (False, True):
            plan = su.plan(bulk, "insert", True)
            reads = [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps if s.command == "find"]
            self.assertEqual(reads, [[{"_id": 1, "value": x, "seed": True}] for x in (5, 7, 7)])
            with self.assertRaises(Violation):
                check(reads[0], [{"_id": 1, "value": 7}], {})
            ordinary = su.plan(bulk, "ordinary", False)
            self.assertEqual(ordinary.steps[1].expect.fields["cursor"].fields["firstBatch"],
                             [{"_id": 1, "value": 7}])

    def test_no_mutation_on_failure(self):
        for case in ("absent", "disabled", "empty", "scalar"):
            state = {1: {"_id": 1, "value": 4}}
            reply = writes.update(state, {"update": "x", "updates": [su.change(False, case)]}, set())
            self.assertEqual(state[1], {"_id": 1, "value": 4})
            self.assertEqual(reply.fields["writeErrors"][0].fields["code"].value, 9)
            with self.assertRaises(Violation):
                check(reply, {"ok": 1, "n": 1, "nModified": 1}, {})

    def test_errors_do_not_shift_upsert_indexes(self):
        for bulk in (False, True):
            for ordered in (False, True):
                result, read = su.batch(bulk, ordered, True).steps
                rows = read.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual([row["_id"] for row in rows], [0] if ordered else [0, 2])
                fields = result.expect.fields
                if bulk:
                    self.assertEqual(fields["nErrors"], 1 if ordered else 2)
                elif ordered:
                    self.assertEqual(fields["writeErrors"][0].fields["index"].value, 1)
                else:
                    indices = [item.fields["index"].value for item in fields["upserted"].members]
                    self.assertEqual(indices, [0, 2])

    def test_reject_ambiguous_identity_in_the_model(self):
        item = su.change(False, "insert")
        item["c"]["new"]["_id"] = 2
        with self.assertRaises(Unsupported):
            writes.update({}, {"update": "x", "updates": [item]}, set())
