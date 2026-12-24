"""Keep the bound transaction, malformed command and visibility checks inseparable."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
from mongo80 import child_sessions as child, declared_transactions as cases
from mongo80.terms import Binary, Number, same_pattern
import release_inputs


class TransactionDeclarations(unittest.TestCase):
    def test_single_start_field_and_original_commit(self):
        plans = list(cases.histories())
        self.assertEqual(len(plans), len(cases.START) + 2 * len(cases.TOKEN))
        for path, plan in zip(cases.START, plans[:8], strict=True):
            start, _, bad, empty, valid, finish, read, end = plan.steps
            self.assertTrue(same_pattern(start, child.start()) and same_pattern(end, child.end()))
            self.assertTrue(same_pattern(empty, child.read(plan.name, False)))
            self.assertTrue(same_pattern(read, child.read(plan.name, True)))
            self.assertEqual(finish.command, "commitTransaction")
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertEqual(valid.request["lsid"], finish.request["lsid"])
            self.assertEqual(valid.request["txnNumber"], finish.request["txnNumber"])
            value, = release_inputs.occurrences(bad.request, path)
            self.assertEqual(value, "wrong" if path == "lsid.uid" else Binary(b"wrong"))
            repaired = deepcopy(bad.request)
            key = path.split(".")[0]
            repaired[key] = valid.request[key]
            self.assertEqual(repaired, valid.request)

    def test_same_router_recovery_closes_only_the_original_write(self):
        for path in cases.TOKEN:
            for action in ("abort", "commit"):
                plan = cases.history(path, action)
                _, _, insert, bad, empty, finish, read, _ = plan.steps
                self.assertEqual(bad.command, action + "Transaction")
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                token = insert.expect.fields["recoveryToken"]
                self.assertEqual(finish.request, {**bad.request, "recoveryToken": token})
                self.assertTrue(same_pattern(empty, child.read(plan.name, False)))
                self.assertTrue(same_pattern(read, child.read(plan.name, action == "commit")))

    def test_reject_unrelated_member_or_missing_postcondition(self):
        plan = cases.history(cases.TOKEN[0], "commit")
        finish = plan.steps[5]
        stale = replace(finish, request={**finish.request, "recoveryToken": {"recoveryShardId": "other"}})
        steps = plan.steps[:5] + (stale,) + plan.steps[6:]
        rules = {key: {} for step in plan.steps for key in step.rules}
        for modified in (steps, plan.steps[:4] + plan.steps[5:]):
            with self.assertRaisesRegex(ValueError, "invalid child session"):
                contract.validate([replace(plan, steps=modified)], rules)
