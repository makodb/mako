from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import commit_programs as model
from mongo80.terms import Long, Ref, Timestamp, Violation, check


def steps(plan):
    return [step for step in plan.steps if "client.commit_program" in step.rules]


def command(step):
    event, = step.expect.fields["events"]
    return event["command"]


class CommitPrograms(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.commit_cases()
        cls.rules = contract.rulebook()

    def test_vectors_only_include_inputs_and_bind_a_separate_history(self):
        rows = [row for row in sources.rows("unified") if row["suite"] == model.SUITE + ".json"]
        self.assertEqual(len(rows), 10)
        self.assertEqual([row["history"] for row in rows], [p.name for p in self.plans])
        for vector in sources.rows("commit_programs"):
            self.assertEqual(set(vector), {"testIndex", "steps", "retryWrites"})
            self.assertTrue(all(set(step) == {"name", "arguments"} for step in vector["steps"]))
        self.assertEqual([p.retry_writes for p in self.plans], [True] * 8 + [False] * 2)

    def test_empty_attempts_consume_numbers_and_emit_no_command(self):
        calls = steps(self.plans[1])
        self.assertEqual([s.command for s in calls], [None, None, None, None, "insert", "commitTransaction"])
        self.assertTrue(all(s.expect.fields["events"] == [] for s in calls[:4]))
        self.assertEqual(command(calls[4]).fields["txnNumber"], Long(2))
        self.assertIn("readConcern", command(calls[4]).absent)
        self.assertEqual(command(steps(self.plans[7])[-2]).fields["txnNumber"], Long(3))

    def test_repeated_commit_preserves_identity_and_promotes_concern(self):
        commits = [command(s) for s in steps(self.plans[2]) if s.command == "commitTransaction"]
        self.assertEqual(len(commits), 3)
        self.assertIn("writeConcern", commits[0].absent)
        for entry in commits[1:]:
            self.assertEqual(entry.fields["lsid"], commits[0].fields["lsid"])
            self.assertEqual(entry.fields["txnNumber"], commits[0].fields["txnNumber"])
            concern = entry.fields["writeConcern"]
            check(concern, {"w": "majority", "wtimeout": Long(10000)}, {})
            for bad in ({"w": 1, "wtimeout": 10000}, {"w": "majority"}, {"w": "majority", "wtimeout": 0}):
                with self.assertRaises(Violation):
                    check(concern, bad, {})

    def test_unsatisfiable_commit_still_changes_data_and_rejects_both_labels(self):
        plan = self.plans[3]
        call = steps(plan)[-1]
        fields = call.expect.fields
        self.assertEqual(command(call).fields["writeConcern"], {"w": 10})
        self.assertIs(fields["success"], False)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": 1}])
        self.assertEqual(plan.steps[plan.steps.index(call) + 1].expect.fields["state"], model.State.COMMITTED.value)
        for name in model.LABELS:
            with self.assertRaises(Violation):
                check(fields["commitLabels"], {**fields["commitLabels"], name: True}, {})
        bad = replace(call, request={k: v for k, v in call.request.items() if k != "inspectCommitLabels"})
        with self.assertRaisesRegex(ValueError, "invalid commit program"):
            contract.validate([replace(plan, steps=tuple(bad if s is call else s for s in plan.steps))],
                              self.rules, "client")

    def test_ordinary_write_resets_state_and_keeps_causal_time(self):
        for plan in self.plans[-2:]:
            *_, outside, invalid = steps(plan)
            body = command(outside)
            self.assertTrue({"autocommit", "startTransaction", "txnNumber"} <= set(body.absent))
            time = body.fields["readConcern"]["afterClusterTime"]
            self.assertIsInstance(time, Ref)
            with self.assertRaises(Violation):
                check(time, Timestamp(1 << 32), {time.name: Timestamp(2 << 32)})
            self.assertEqual(invalid.expect.fields["events"], [])
            self.assertIs(invalid.expect.fields["error"].fields["invalidState"], True)
            self.assertEqual(plan.steps[plan.steps.index(outside) + 1].expect.fields["state"], model.State.NONE.value)
