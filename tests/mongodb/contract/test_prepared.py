import unittest
from dataclasses import replace

import contract
import run
from mongo80 import routing
from mongo80 import prepared as prep
from mongo80.terms import Long, Timestamp, Violation, check


class PreparedTransactions(unittest.TestCase):
    def test_preparation_always_uses_an_isolated_initialized_shard(self):
        cases = [plan for plan in prep.histories() if any(s.command == prep.SETUP for s in plan.steps)]
        setup = routing.bootstrap()
        groups = list(run.deployment_groups([setup, *cases]))
        self.assertEqual(groups, [(setup.profile, [setup, case]) for case in cases])
        for plan in cases:
            self.assertEqual([s.command for s in plan.steps if not s.on_member], ["create"])

    def test_unregistered_preparation_is_rejected_even_for_equal_numeric_values(self):
        plan = prep.case("kill")
        altered = tuple(replace(s, request={**s.request, prep.SETUP: True}) if s.command == prep.SETUP else s
                        for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "invalid transaction preparation"):
            contract.validate([replace(plan, steps=altered)], contract.rulebook())

    def test_repeated_preparation_binds_one_positive_timestamp(self):
        first, again = prep.setup(), prep.setup(True)
        for bad in (Timestamp(0), 1, Long(4), None):
            with self.assertRaises(Violation):
                check(first.expect, {"ok": 1, "prepareTimestamp": bad}, {})
        env = {}
        value = {"ok": 1, "prepareTimestamp": Timestamp(35)}
        check(first.expect, value, env)
        check(again.expect, value, env)
        with self.assertRaises(Violation):
            check(again.expect, {"ok": 1, "prepareTimestamp": Timestamp(36)}, env)

    def test_finished_timestamp_type_is_independent_of_write_visibility(self):
        plan = prep.committed()
        commit, first, bad, second, retry, last, _ = plan.steps[-7:]
        self.assertEqual(commit.request["commitTimestamp"], prep.TS)
        self.assertEqual(bad.request, {**commit.request, "commitTimestamp": 5})
        self.assertNotIn("commitTimestamp", retry.request)
        for read in (first, second, last):
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [prep.DOC])
        check(bad.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})
        for wrong in ({"ok": 1}, {"ok": 0, "code": 72, "errmsg": "options"}):
            with self.assertRaises(Violation):
                check(bad.expect, wrong, {})

    def test_kill_cannot_replace_the_timestamp_or_the_session(self):
        for action in "kill", "pattern", "all":
            plan = prep.case(action)
            first, retry = [s for s in plan.steps if s.command == "commitTransaction"]
            self.assertEqual(first.request["commitTimestamp"], prep.TS)
            self.assertNotIn("commitTimestamp", retry.request)
            self.assertEqual({k: v for k, v in first.request.items() if k != "commitTimestamp"}, retry.request)
            self.assertEqual(first.request["lsid"], prep.IDENTITY)

    def test_writes_on_prepared_transaction_check_transient_label(self):
        response = {"ok": 0, "errmsg": "pending", "code": 267, "codeName": "PreparedTransactionInProgress"}
        for step in prep.withheld("contract"):
            if step.command in ("delete", "insert", "update"):
                with self.assertRaises(Violation):
                    check(step.expect, response, {})
                check(step.expect, {**response, "errorLabels": ["TransientTransactionError"]}, {})
