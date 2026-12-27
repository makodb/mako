from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import sources
from mongo80 import overload_txn as model
from mongo80.terms import Long, Unsupported
from mongo80.transaction_client import State


class OverloadedTransaction(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("overload_txn")}
        cls.plans = {key: model.compile_program(row) for key, row in cls.rows.items()}

    def test_first_attempt_is_still_first_after_reselection(self):
        for index in (0, 1, 2):
            plan, offsets = self.plans["writes", index]
            position = self.rows["writes", index]["position"]
            step = plan.steps[offsets[position]]
            events = step.expect.fields["events"]
            self.assertEqual(len(events), 3 if index == 1 else 2)
            for e in events:
                cmd = e["command"]
                self.assertIs(cmd.fields["autocommit"], False)
                self.assertEqual(cmd.fields["txnNumber"], Long(1))
                if index == 2:
                    self.assertIs(cmd.fields["startTransaction"], True)
                else:
                    self.assertIn("startTransaction", cmd.absent)
            _, relay = driver.attempt_position(plan, "overloadFaults")
            if index != 2:
                self.assertIsNone(relay.next_action("insert"))
            self.assertEqual(relay.next_action("insert")["error"]["code"], 112)

    def test_exhausted_completion_distinguishes_local_state_from_storage(self):
        for operation in ("abort", "commit"):
            plan, offsets = self.plans[operation, 1]
            step = plan.steps[offsets[-1]]
            self.assertEqual(step.expect.fields["success"], operation == "abort")
            state = State.COMMITTED if operation == "commit" else State.ABORTED
            self.assertEqual(plan.steps[offsets[-1] + 1].expect.fields["state"], state.value)
            self.assertEqual(plan.steps[-1].expect.fields["rows"], [])
            for event in step.expect.fields["events"]:
                self.assertIn("writeConcern", event["command"].absent)
                self.assertIn("startTransaction", event["command"].absent)
            self.assertEqual([e["phase"] for e in step.expect.fields["attemptEvents"]], ["started", "failed"] * 3)

    def test_only_a_delivered_commit_publishes_documents(self):
        for (suite, index), (plan, offsets) in self.plans.items():
            if suite == "abort" or index != 0:
                expected = []
            elif suite == "writes":
                expected = [{"_id": 1}, {"_id": 2}]
            else:
                expected = [{"_id": 1}]
            self.assertEqual(plan.steps[-1].expect.fields["rows"], expected)
            if suite == "reads":
                self.assertEqual(plan.steps[offsets[-2]].expect.fields["rows"], [] if index else [{"_id": 1}])

    def test_unrelated_commands_and_changed_states_are_rejected(self):
        row = deepcopy(self.rows["abort", 1])
        row["position"] = 1
        with self.assertRaises(Unsupported):
            model.compile_program(row)
        plan = contract.overload_transactions()[0]
        with self.assertRaisesRegex(ValueError, "overload program"):
            contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook(), "client")
