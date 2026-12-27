import unittest

from mongo80 import qe_bulk as b, queryable as q
from mongo80.terms import Violation, check
import published_qe_bulk as audit
import sources


class BulkReplacementTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_source_and_explicit_bulk_plans(self):
        contracts = [row for row in sources.rows("conditional") if row["model"] == "qe_bulk"]
        self.assertEqual(contracts, list(audit.cases(self.inputs)))
        self.assertEqual([row["explicitHistory"] for row in contracts], [plan.name for plan in b.histories(self.inputs)])
        self.assertEqual(contracts[1]["operations"][0]["expectError"]["errorContains"], b.MESSAGE)
        for multiple in (False, True):
            demo = b.Example(multiple)
            plan = demo.program(self.inputs)
            op, = [s for s in plan.steps if s.request["api"] == "mongoc_bulkwrite_execute"]
            ns, = op.expect.fields["events"][-1]["command"].fields["nsInfo"]
            self.assertEqual(ns, {"ns": b.NS, "encryptionInformation": b.schema()})
            self.assertEqual(len(op.request["models"]), 1 + multiple)
            self.assertEqual(plan.steps[-1].request["clientSlot"], 1)
            self.assertEqual(len(plan.steps[-1].expect.fields["rows"].members), len(demo.rows()))

    def test_unchanged_neighbor_and_original_id(self):
        demo = b.Example(False)
        self.assertEqual([r[b.CASE.path] for r in demo.rows(final=True)], [44, 22, 33])
        result = demo.program(self.inputs).steps[-2].expect.fields["rows"]
        check(result, list(reversed(demo.rows(final=True))), {})
        with self.assertRaises(Violation):
            check(result, [{"_id": i, b.CASE.path: 44} for i in range(1, 4)], {})

    def test_invalid_batch_requires_server_error_without_partial_results(self):
        demo = b.Example(True)
        op = demo.write()
        self.assertIn("result", op.expect.absent)
        err = op.expect.fields["exception"]
        with self.assertRaises(Violation):
            check(err.fields["errorReply"], {"ok": 0, "code": 72, "errmsg": "test", "codeName": "BadValue"}, {})
        with self.assertRaises(Violation):
            check(list(demo.check())[-1].expect.fields["rows"], [{"_id": 1, q.SAFE: []}], {})
