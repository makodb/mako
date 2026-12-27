import unittest

import contract
from mongo80.terms import Long, Unsupported, Violation, check
from mongo80.transactions import Transactions, read, transient
from mongo80.transaction_client import State, TransactionClient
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

    def test_failure_identity_and_labels_are_mandatory(self):
        expected = transient(112, "WriteConflict")
        reply = {"ok": 0, "code": 112, "codeName": "WriteConflict", "errmsg": "retry"}
        label = "TransientTransactionError"
        check(expected, {**reply, "errorLabels": ["extra", label]}, {})
        for labels in ([], [label, "UnknownTransactionCommitResult"], [label, None], label):
            with self.assertRaises(Violation):
                check(expected, {**reply, "errorLabels": labels}, {})
        for fields in ({"ok": 1}, {"code": 251}, {"codeName": "NoSuchTransaction"}):
            with self.assertRaises(Violation):
                check(expected, {**reply, "errorLabels": [label], **fields}, {})

    def test_conflicts_require_shared_key_and_cannot_commit(self):
        m = self.m
        m.begin(self.a)
        m.issue({"insert": "c", "documents": [{"_id": 2}]}, self.a)
        m.begin(self.b)
        with self.assertRaises(Unsupported):
            m.conflict(self.b, "c", 3)
        m.conflict(self.b, "c", 2)
        self.assertNotIn(self.b, m.pending)
        with self.assertRaises(Unsupported):
            m.issue(read("c"), self.b)
        m.end(self.a, True)
        m.end(self.b, True)
        self.assertEqual(m.committed["c"].data[2], {"_id": 2})
        self.assertEqual(m.steps[-1].expect.fields["codeName"], "NoSuchTransaction")

    def test_independent_commits_preserve_both_namespaces(self):
        m = self.m
        m.issue({"insert": "d", "documents": [{"_id": 1}]})
        for sid, name in ((self.a, "c"), (self.b, "d")):
            m.begin(sid)
            m.issue({"insert": name, "documents": [{"_id": 2, "name": name}]}, sid)
        self.assertIn("txn.disjoint", m.steps[-1].rules)
        m.end(self.b, True)
        self.assertNotIn(2, m.committed["c"].data)
        m.end(self.a, True)
        for name in ("c", "d"):
            self.assertEqual(m.committed[name].data[2]["name"], name)


class TransactionClientTests(unittest.TestCase):
    def test_local_errors_preserve_state_and_emit_no_commands(self):
        c = TransactionClient("local_validation")
        c.complete(False)
        self.assertEqual(c.state, State.NONE)
        c.begin()
        c.begin()
        self.assertEqual(c.state, State.STARTING)
        c.complete(False)
        c.complete(True)
        c.complete(False)
        self.assertEqual(c.state, State.ABORTED)
        c.begin()
        c.complete(True)
        c.complete(True)
        self.assertEqual(c.state, State.COMMITTED)
        for call in c.calls:
            self.assertEqual(call.expect.fields["events"], [])

    def test_repeated_commit_keeps_number_and_adjusts_only_acknowledgment_policy(self):
        for timeout in (None, 2300):
            c = TransactionClient("repeat")
            c.begin(level="snapshot", timeout=timeout, max_commit=9000)
            c.insert([{"_id": 1}])
            first = c.calls[-1].expect.fields["events"][0]["command"]
            self.assertIs(first.fields["startTransaction"], True)
            self.assertEqual(first.fields["readConcern"], {"level": "snapshot"})
            c.complete(True)
            c.complete(True)
            initial, again = (call.expect.fields["events"][0]["command"] for call in c.calls[-2:])
            self.assertEqual(initial.fields["txnNumber"], again.fields["txnNumber"])
            self.assertEqual(initial.fields["lsid"], again.fields["lsid"])
            self.assertEqual(initial.fields["writeConcern"]["w"], 1)
            wc = again.fields["writeConcern"]
            check(wc, {"w": "majority", "wtimeout": Long(timeout or 10000)}, {})
            for bad in ({"w": 1}, {"w": "majority"}, {"w": "majority", "wtimeout": True}):
                with self.assertRaises(Violation):
                    check(wc, bad, {})
            self.assertEqual(c.data, {1: {"_id": 1}})

    def test_abort_discards_pending_client_model_changes(self):
        c = TransactionClient("discard")
        c.insert([{"_id": 1}])
        c.begin()
        c.update({"_id": 1}, {"$set": {"v": 1}})
        self.assertIn("v", c.data[1])
        c.complete(False)
        self.assertEqual(c.data, {1: {"_id": 1}})
        c.find({})
        self.assertEqual(c.state, State.NONE)
