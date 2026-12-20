import unittest

import contract
from mongo80.terms import Long, Unsupported, Violation, check
from mongo80.transactions import Transactions, read
import run


class TransactionTests(unittest.TestCase):
    def setUp(self):
        self.m = Transactions("unit")
        self.m.issue({"insert": "c", "documents": [{"_id": 1}]})
        self.a, self.b = self.m.session(), self.m.session()

    def test_visibility_changes_only_on_commit(self):
        m = self.m
        m.begin(self.a)
        m.begin(self.b)
        m.issue({"insert": "c", "documents": [{"_id": 2}]}, self.a)

        def verify(session, ids):
            m.issue(read("c"), session)
            expect = m.steps[-1].expect
            cursor = {"firstBatch": [{"_id": i} for i in ids], "id": Long(0), "ns": "contract.c"}
            check(expect, {"ok": 1, "cursor": cursor}, {})
            cursor["firstBatch"].append({"_id": 3})
            with self.assertRaises(Violation):
                check(expect, {"ok": 1, "cursor": cursor}, {})

        verify(self.a, [1, 2])
        verify(self.b, [1])
        verify(None, [1])
        m.end(self.a, True)
        verify(None, [1, 2])
        verify(self.b, [1])
        with self.assertRaisesRegex(Unsupported, "stale snapshot"):
            m.issue({"delete": "c", "deletes": [{"q": {"_id": 1}, "limit": 1}]}, self.b)
        m.end(self.b, True)
        verify(None, [1, 2])
        m.begin(self.a)
        m.issue({"insert": "c", "documents": [{"_id": 3}]}, self.a)
        verify(self.a, [1, 2, 3])
        m.end(self.a, False)
        verify(None, [1, 2])
        self.assertEqual(m.finish().profile, "replica")

    def test_no_implicit_transaction_or_cursor_transfer(self):
        m = self.m
        with self.assertRaises(Unsupported):
            m.issue(read("c"), self.a)
        m.begin(self.a, "snapshot")
        with self.assertRaises(Unsupported):
            m.begin(self.a)
        with self.assertRaises(Unsupported):
            m.end(self.a, True)
        handle = m.issue({**read("c"), "batchSize": 0}, self.a)
        with self.assertRaises(Unsupported):
            m.end(self.a, True)
        with self.assertRaises(Unsupported):
            m.issue({"getMore": handle, "collection": "c"})
        with self.assertRaises(Unsupported):
            m.issue({**read("c"), "readConcern": {"level": "local"}}, self.a)
        with self.assertRaises(Unsupported):
            m.finish()

    def test_snapshot_cannot_borrow_an_outside_cursor(self):
        m = self.m
        handle = m.issue({**read("c"), "batchSize": 0})
        m.begin(self.b)
        with self.assertRaisesRegex(Unsupported, "outside cursor"):
            m.issue({"getMore": handle, "collection": "c"}, self.b)
        self.assertIsNone(m.pending[self.b].snapshot)

    def test_fields_scope_across_consecutive_transactions(self):
        plans = run.selected("transactions", "transactions-cursor")
        self.assertEqual(["replica-init", "transactions-cursor"], [p.name for p in plans])
        number = 0
        for step in plans[1].steps:
            cmd = step.request
            if "lsid" not in cmd:
                continue
            first = "startTransaction" in cmd
            terminal = step.command == "commitTransaction"
            if first:
                number += 1
                self.assertIs(cmd["startTransaction"], True)
            self.assertIs(cmd["autocommit"], False)
            self.assertIs(type(cmd["txnNumber"]), Long)
            self.assertEqual(cmd["txnNumber"], number)
            self.assertEqual("readConcern" in cmd, first)
            self.assertEqual("writeConcern" in cmd, terminal)
        self.assertEqual(number, 2)
