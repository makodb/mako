from dataclasses import replace
import unittest

import contract
from mongo80 import index_cleanup as model, metadata_indexes, owner_indexes, owners
from mongo80.terms import Unsupported, Violation, check


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class IndexCleanup(unittest.TestCase):
    def test_require_the_missing_shard_before_removal_and_a_clean_report_after(self):
        for shard in owner_indexes.MEMBERS:
            other, = set(owner_indexes.MEMBERS) - {shard}
            for name, chosen in model.CASES.items():
                plan = model.program(shard, name)
                i, = [i for i, step in enumerate(plan.steps) if model.DROP in step.rules]
                step = plan.steps[i]
                self.assertFalse(step.on_member)
                self.assertNotIsInstance(step, owners.DataStep)
                self.assertEqual(step.request["index"], {"rank": 1} if name == "key" else chosen.name)
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 0, "code": 27}, {})
                before, after = plan.steps[i-1], plan.steps[i+4]
                self.assertTrue(before.request["checkIndexes"] and after.request["checkIndexes"])
                report, = batch(before).members
                info = report.fields["details"].fields["info"]
                finding = dict(indexName=chosen.name, missingFromShards=[other], inconsistentProperties=[])
                check(info, finding, {})
                for wrong in ([shard], [], [shard, other]):
                    with self.assertRaises(Violation):
                        check(info, {**finding, "missingFromShards": wrong}, {})
                check(batch(after), [], {})
                with self.assertRaises(Violation):
                    check(batch(before), [], {})

    def test_preserve_unrelated_index_on_both_members_and_router(self):
        expected = [i.specification() for i in (metadata_indexes.PRIMARY, model.LABEL)]
        for plan in (*model.histories(), *model.recovery()):
            i, = [i for i, s in enumerate(plan.steps) if model.DROP in s.rules]
            first, second, routed = plan.steps[i+1:i+4]
            self.assertTrue(first.on_member)
            self.assertIs(type(second), owners.DataStep)
            self.assertIn(owner_indexes.LIST, routed.rules)
            for step in (first, second, routed):
                check(batch(step), expected, {})
                for bad in (expected[1:], expected[:1], expected + [model.RANK.specification()]):
                    with self.assertRaises(Violation):
                        check(batch(step), bad, {})
            self.assertEqual(plan.steps[-1].command, "find")

    def test_reopen_on_each_side_of_the_drop_and_refuse_a_changed_owner(self):
        for plan in model.recovery():
            i, = [i for i, s in enumerate(plan.steps) if model.DROP in s.rules]
            a, b = [i for i, s in enumerate(plan.steps) if s.reopen_before]
            self.assertTrue(a < i < b)
            self.assertTrue(all(plan.steps[j].preserve == ("partitionId",) for j in (a, b)))
            self.assertTrue(any(owner_indexes.LIST in step.rules for step in plan.steps[b:]))
            bad = replace(plan, steps=plan.steps[:i-3] + plan.steps[i-2:])
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())
        with self.assertRaises(Unsupported):
            model.program("unknown", "name")
