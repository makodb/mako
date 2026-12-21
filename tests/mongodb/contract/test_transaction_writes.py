from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import transaction_writes as model
from mongo80.terms import Long, Violation, check


def writes(plan):
    return [step for step in plan.steps if "client.txn_write_program" in step.rules]


def command(step):
    event, = step.expect.fields["events"]
    return event["command"]


class TransactionWrites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.transaction_write_cases()

    def test_source_inputs_bind_only_the_declared_namespace(self):
        first, *rest = sources.rows("transaction_writes")
        self.assertEqual(len(rest), 3)
        self.assertEqual(set(first), {"steps", "testIndex", "suite", "namespace", "majority", "documents"})
        self.assertTrue(all(set(item) == {"name", "arguments"} for item in first["steps"]))
        with self.assertRaisesRegex(ValueError, "one published namespace"):
            model.compile_program({**first, "namespace": "wrong.owner"})

    def test_verbose_results_and_post_commit_effects(self):
        plan = self.plans[0]
        _, bulk, _ = writes(plan)
        result = bulk.expect.fields["result"]
        self.assertEqual((result["deletedCount"], result["upsertedCount"], result["modifiedCount"]), (3, 1, 3))
        self.assertEqual(result["insertResults"], {"0": {"insertedId": 8}})
        with self.assertRaises(Violation):
            check(result, {k: v for k, v in result.items() if k.endswith("Count")}, {})
        self.assertEqual([d["x"] for d in plan.steps[-1].expect.fields["rows"]], [12, 24, 35, 44, 88])

    def test_transaction_concern_overrides_default_only_at_commit(self):
        plan = self.plans[1]
        self.assertIs(plan.majority, True)
        _, bulk, commit = writes(plan)
        self.assertTrue({"writeConcern", "readConcern"} <= set(command(bulk).absent))
        self.assertEqual(command(commit).fields["writeConcern"], {"w": 1})
        with self.assertRaisesRegex(ValueError, "invalid commit program"):
            contract.validate([replace(plan, majority=False)], contract.rulebook(), "client")

    def test_local_rejection_leaves_starting_and_does_no_writes(self):
        plan = self.plans[2]
        _, invalid = writes(plan)
        self.assertEqual(invalid.expect.fields["events"], [])
        self.assertIn("result", invalid.expect.absent)
        self.assertIs(invalid.expect.fields["exception"].fields["invalidArgument"], True)
        self.assertEqual(plan.steps[plan.steps.index(invalid) + 1].expect.fields["state"], model.State.STARTING.value)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], list(sources.rows("transaction_writes"))[2]["documents"])

    def test_abort_does_not_undo_the_number_increment(self):
        plan = self.plans[3]
        cmds = [command(s) for s in writes(plan) if s.command]
        self.assertEqual([c.fields["txnNumber"] for c in cmds], list(map(Long, (1, 1, 2, 3, 3, 4))))
        for cmd in cmds[2::3]:
            self.assertTrue({"autocommit", "startTransaction"} <= set(cmd.absent))
        with self.assertRaises(Violation):
            check(cmds[-1].fields["txnNumber"], Long(3), {})
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": n} for n in [1, 2, 4, 5]])
