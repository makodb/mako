from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import call, patch

import contract
import run
from mongo80 import index_cleanup as model, metadata_indexes, owner_indexes, owners
from mongo80.terms import Unsupported, Violation, check


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class IndexCleanup(unittest.TestCase):
    def test_peer_error_identifies_the_owner_without_the_secondary(self):
        env = {"member": "localhost:1234", "dataMember": "localhost:2345"}
        installed, peer = "rs/localhost:1234", "east/localhost:2345"
        missing = {"ok": 0, "code": 27, "codeName": "IndexNotFound", "errmsg": "missing"}
        dropped = {"ok": 1, "nIndexesWas": 3}
        plan = model.program("config", "name")
        n, = [i for i, step in enumerate(plan.steps, 1) if model.DROP in step.rules]
        partial = {**missing, "raw": {installed: dropped, peer: missing}}
        with patch("wire.observe", return_value=partial), patch("wire.connect") as diagnostic:
            self.assertFalse(run.check_cleanup(None, None, plan, n, env))
            diagnostic.assert_not_called()
        for invalid in ({installed: missing, peer: dropped}, {installed: dropped},
                        {installed: dropped, peer: {**missing, "code": 26}},
                        {installed: {**dropped, "nIndexesWas": 2}, peer: missing},
                        {installed: missing, peer: missing}):
            with self.assertRaises(Violation):
                check(plan.steps[n-1].expect, {**partial, "raw": invalid}, env)
        again, = [s for s in plan.steps if model.ABSENT in s.rules]
        check(again.expect, {**missing, "raw": {peer: missing, installed: missing}}, env)
        for invalid in (partial, {"ok": 1}, missing):
            with self.assertRaises(Violation):
                check(again.expect, invalid, env)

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

    def test_diagnostic_reads_after_rejection_never_pass_the_original_command(self):
        plan = model.program("config", "name")
        number, = [i for i, step in enumerate(plan.steps, 1) if model.DROP in step.rules]
        deployment = SimpleNamespace(port=1234, data_port=2345, router_port=3456)
        with patch("wire.observe", return_value={"ok": 0, "code": 27, "errmsg": "missing"}) as drop, \
                patch("wire.connect") as connect, patch("wire.exchange") as read:
            read.side_effect = [None, Violation("stale"), OSError(), None]
            with self.assertRaisesRegex(Violation, "command error 27.*passed, failed, unavailable, passed"):
                run.check_cleanup(None, deployment, plan, number, {})
            drop.assert_called_once()
            self.assertEqual(connect.call_args_list, [call(port) for port in (1234, 2345, 3456, 3456)])
            self.assertEqual([c.args[2] for c in read.call_args_list], list(plan.steps[number:number+4]))
            read.side_effect = None
            with self.assertRaisesRegex(Violation, "passed, passed, passed, passed"):
                run.check_cleanup(None, deployment, plan, number, {})

    def test_no_diagnostic_on_success_bad_reply_or_unapproved_schedule(self):
        plan = model.program("east", "restart")
        number, = [i for i, step in enumerate(plan.steps, 1) if model.DROP in step.rules]
        env = {"member": "localhost:1234", "dataMember": "localhost:2345"}
        ok = {"ok": 1, "raw": {"east/localhost:2345": {"ok": 1}}}
        with patch("wire.observe", return_value=ok) as drop, patch("wire.connect") as connect:
            self.assertTrue(run.check_cleanup(None, None, plan, number, env))
            drop.return_value = {"ok": 0, "code": "invalid"}
            with self.assertRaises(Violation):
                run.check_cleanup(None, None, plan, number, {})
            with self.assertRaises(ValueError):
                run.check_cleanup(None, None, replace(plan, steps=plan.steps[:-1]), number, {})
            with self.assertRaises(ValueError):
                run.check_cleanup(None, None, plan, number + 1, {})
            self.assertEqual(drop.call_count, 2)
            connect.assert_not_called()
