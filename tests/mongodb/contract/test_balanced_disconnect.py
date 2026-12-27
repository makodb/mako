"""Distinguish exact socket ownership, transaction counters and session visibility."""

from dataclasses import replace
import unittest
from unittest.mock import Mock

import run
import wire
from mongo80 import balanced_disconnect as model
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class Cleanup(unittest.TestCase):
    def test_only_registered_sockets(self):
        self.assertEqual(len({p.name for p in model.histories()}), 6)
        for plan in model.histories():
            close, = [s for s in plan.steps if type(s) is model.Disconnect]
            listener = 32123
            left, right, observer = Mock(), Mock(), Mock()
            connections = {(listener, 0): left, (listener, 1): right, 123: observer}
            with self.assertRaisesRegex(ValueError, "missing"):
                run.disconnect_application(plan, close, {}, listener)
            for wrong in (replace(close, drop_slot=bool(close.drop_slot)), replace(close, pending=None)):
                with self.assertRaisesRegex(ValueError, "invalid"):
                    run.disconnect_application(plan, wrong, connections, listener)
                changed = replace(plan, steps=tuple(wrong if s is close else s for s in plan.steps))
                with self.assertRaisesRegex(ValueError, "invalid"):
                    run.disconnect_application(changed, wrong, connections, listener)
            run.disconnect_application(plan, close, connections, listener)
            owner, other = (right, left) if close.drop_slot else (left, right)
            owner.close.assert_called_once_with()
            other.close.assert_not_called()
            observer.close.assert_not_called()
            self.assertEqual(connections, {(listener, 1 - close.drop_slot): other, 123: observer})
            with self.assertRaisesRegex(ValueError, "missing"):
                run.disconnect_application(plan, close, connections, listener)
        for key in (True, -1, 2):
            with self.assertRaises(Unsupported):
                model.transactions(key)
            with self.assertRaises(Unsupported):
                model.cursors(key)

    def test_exact_deltas(self):
        def row(a, c, o):
            return {"ok": 1.0, "transactions": {"totalAborted": Long(a), "totalCommitted": Long(c),
                                               "currentOpen": Long(o)}}

        bindings = {}
        check(model.status("before").expect, row(7, 4, 0), bindings)
        check(model.status("ready").expect, row(7, 4, 2), bindings)
        after = model.status("after", 1)
        check(after.pending, row(7, 4, 2), bindings)
        check(after.expect, row(8, 4, 1), bindings)
        for bad in (row(8, 4, 0), row(9, 4, 1), row(8, 5, 1)):
            for pred in (after.pending, after.expect):
                with self.assertRaises(Violation):
                    check(pred, bad, bindings)
        check(model.status("committed").expect, row(8, 5, 0), bindings)

    def test_listing_is_independent(self):
        session = Binary(bytes(range(16)), 4)
        step = model.idle(0, transaction=True, disconnected=True)
        params = {"txnNumber": Long(0)}
        row = {"type": "idleSession", "lsid": {"id": session}, "transaction": {"parameters": params}}
        value = {"ok": 1.0, "cursor": {"ns": "admin.$cmd.aggregate", "id": Long(0), "firstBatch": []}}
        bindings = {"owner": session}
        check(step.expect, value, bindings)
        self.assertTrue(wire.comparison(step.review, value))
        value["cursor"]["firstBatch"].append(row)
        check(step.expect, value, bindings)
        self.assertFalse(wire.comparison(step.review, value))
        params["txnNumber"] = Long(1)
        with self.assertRaises(Violation):
            check(step.expect, value, bindings)

    def test_only_sibling_write_commits(self):
        for slot in (0, 1):
            step = model.transactions(slot, write=True).steps[-1]
            reply = {"ns": "contract.balanced_close_txn", "id": Long(0),
                     "firstBatch": [*model.ROWS, {"_id": 11 - slot}]}
            check(step.expect, {"ok": 1.0, "cursor": reply}, {})
            reply["firstBatch"][-1]["_id"] = 10 + slot
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1.0, "cursor": reply}, {})
