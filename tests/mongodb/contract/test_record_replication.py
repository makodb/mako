from dataclasses import replace
import unittest

import contract
import reference_report
import run
import voter_target
from mongo80 import record_replication as records, voters
from mongo80.terms import Bind, Long, RecordBatch, Ref, Violation, check


class ReplicatedRecords(unittest.TestCase):
    def test_complete_member_mapping_preserves_keys_width_and_uniqueness(self):
        rows = [{"_id": i, "$recordId": Long(3 - i)} for i in range(3)]
        bind = Bind("records", RecordBatch(3))
        env = {"leftId": 1}
        for bad in (rows[:2], list(reversed(rows)), [*rows[:2], {"_id": 2, "$recordId": Long(2)}],
                    [*rows[:2], {"_id": 2, "$recordId": 1}]):
            with self.assertRaises(Violation):
                check(bind, bad, env)
        self.assertNotIn("records", env)
        check(bind, rows, env)
        check(Ref("records"), rows, env)
        for wrong in (Long(4), 1):
            with self.assertRaises(Violation):
                check(Ref("records"), [*rows[:2], {"_id": 2, "$recordId": wrong}], env)

    def test_private_group_cannot_be_replaced_or_combined_with_an_election_fixture(self):
        self.assertIn(records.SUITE, reference_report.SERVER)
        self.assertFalse(voter_target.record_selection([voters.bootstrap(), voters.abort_idle()]))
        setup, plan = group = run.selected(records.SUITE, None)
        self.assertTrue(voter_target.record_selection(group))
        self.assertEqual(plan, records.history())
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertEqual(len(list(run.deployments(group))), 1)
        for bad in ([plan], [*group, voters.abort_idle()], [setup, replace(plan, steps=plan.steps[:-1])]):
            with self.assertRaisesRegex(ValueError, "record replication"):
                voter_target.record_selection(bad)
        for target, catchup in (("mongodb", True), ("memory", False), ("durable", False)):
            with self.assertRaises(ValueError):
                voter_target.Group(target, None, None, record_ids=True, catchup=catchup)

    def test_live_record_matches_every_oplog_until_the_option_is_disabled(self):
        lookups = [s for s in records.history().steps if "records.oplog" in s.rules]
        self.assertEqual(len(lookups), 12)
        for i, step in enumerate(lookups):
            self.assertEqual(step.via, voters.ROLES[i % 3])
            query = step.request["filter"]
            row, = step.expect.fields["cursor"].fields["firstBatch"]
            base = {"ns": records.NS, "op": "iudi"[i // 3]}
            self.assertEqual(query["op"], base["op"])
            entry = {**base, "rid": Long(9)}
            env = {"single": Long(9)}
            check(row, entry if i < 9 else base, env)
            with self.assertRaises(Violation):
                check(row, {**entry, "rid": Long(8)}, env)
