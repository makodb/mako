import unittest

import contract
from mongo80 import locks
from mongo80.terms import Long, Unsupported, Violation, check
import run


class LockTests(unittest.TestCase):
    def test_counter_requires_balanced_transitions(self):
        model = locks.Barrier("offline")
        with self.assertRaises(Unsupported):
            model.release()
        model.acquire()
        with self.assertRaises(Unsupported):
            model.finish()
        for step, count in zip(locks.counts().steps, (1, 2, 1, 0), strict=True):
            row = {"ok": 1, "lockCount": Long(count), "info": "lock"}
            check(step.expect, row, {})
            for bad in (count + 1, False, count + 0.25):
                with self.assertRaises(Violation):
                    check(step.expect, {**row, "lockCount": bad}, {})

    def test_current_operation_lock_marker_is_conditional(self):
        model = locks.Barrier("status")
        model.status()
        model.acquire()
        model.status()
        free, _, held = model.model.steps
        row = {"ok": 1, "inprog": []}
        lock = {**row, "fsyncLock": True, "info": "unlock"}
        check(free.expect, row, {})
        check(held.expect, lock, {})
        for step, actual in ((held, row), (held, {**lock, "fsyncLock": False}),
                             (free, lock), (free, {**row, "info": "stale"})):
            with self.assertRaises(Violation):
                check(step.expect, actual, {})

    def test_expiration_is_not_an_insert_or_an_unrelated_error(self):
        model = locks.Barrier("writes")
        model.acquire()
        model.insert(1)
        failure = model.model.steps[-1].expect
        item = {"index": 0, "code": 50, "errmsg": "timeout"}
        check(failure, {"ok": 0, "code": 50, "errmsg": "timeout"}, {})
        check(failure, {"ok": 1, "n": 0, "writeErrors": [item]}, {})
        for bad in ({"ok": 1, "n": 0}, {"ok": 1, "n": 1, "writeErrors": [item]},
                    {"ok": 0, "code": 13, "errmsg": "denied"}):
            with self.assertRaises(Violation):
                check(failure, bad, {})
        model.release()
        model.insert(2)
        model.read()
        rows = model.finish().steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(rows, [{"_id": 2}])

    def test_all_operations_and_selection_precedence(self):
        plans = {h.name: h for h in locks.histories()}
        filtered = plans["locks_filters"].steps[0]
        control, all_ops, inserts, commands, own, again = plans["locks_all"].steps
        self.assertEqual(control, again)
        self.assertEqual(control.expect, all_ops.review.expect)
        self.assertEqual(filtered.request["ns"], all_ops.request["ns"])
        empty = {"ok": 1, "inprog": []}
        present = {"ok": 1, "inprog": [{"op": "command"}]}
        for s in (filtered, all_ops, inserts, own):
            check(s.expect, empty, {})
            with self.assertRaises(Violation):
                check(s.expect, present, {})
        check(commands.expect, present, {})
        check(all_ops.review.expect, present, {})
        with self.assertRaises(Violation):
            check(all_ops.review.expect, empty, {})
        with self.assertRaises(Violation):
            check(commands.expect, {"ok": 1, "inprog": [{"op": "insert"}]}, {})

    def test_isolated_children_and_c_counts(self):
        cases = contract.compile_plans("locks")
        self.assertEqual(list(run.deployments(cases)), [("standalone", [p]) for p in cases])
        client, = locks.clients()
        for call, step in zip(client.steps, locks.counts().steps, strict=True):
            self.assertEqual(call.expect.fields["reply"], step.expect)
            self.assertEqual(call.request["database"], "admin")
