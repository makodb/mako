from contextlib import nullcontext
from dataclasses import replace
import unittest
from unittest.mock import Mock, call, patch

import contract
import run
import wire
from mongo80 import index_outage as model, metadata_indexes, outage, owner_indexes, owners, replica
from mongo80.terms import Long, Violation, check


class IndexOutage(unittest.TestCase):
    @staticmethod
    def listing(query, indexes):
        rows = [i.specification() for i in (metadata_indexes.PRIMARY, *indexes)]
        ns = query.request["$db"] + "." + query.request["listIndexes"]
        return {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": rows}}

    def test_stopped_owner_cannot_acknowledge_either_change(self):
        for plan in model.histories(restore=False):
            i, = [i for i, s in enumerate(plan.steps) if type(s) is outage.StopData]
            command, local, read = plan.steps[i:]
            self.assertIs(type(plan.steps[i-1]), owners.DataStep)
            self.assertEqual(plan.steps[i-1].command, "fsync")
            self.assertIn(command.command, ("createIndexes", "dropIndexes"))
            self.assertIn(model.REJECT, command.rules)
            check(command.expect, {"ok": 0, "errmsg": "unavailable"}, {})
            with self.assertRaises(Violation):
                check(command.expect, {"ok": 1, "writeConcernError": {"code": 64}}, {})
            self.assertTrue(local.on_member)
            for allowed in (model.BASE, model.BOTH):
                check(local.expect, self.listing(local, allowed), {})
            for bad in ((), (model.RANK,), (model.LABEL, model.LABEL), (*model.BOTH, owner_indexes.EXPIRY)):
                with self.assertRaises(Violation):
                    check(local.expect, self.listing(local, bad), {})
            self.assertEqual(read.request["filter"], {"_id": 20})

    def test_rejoin_reads_the_old_catalog_before_repair(self):
        for plan in model.histories(restore=True):
            i, = [i for i, step in enumerate(plan.steps) if type(step) is outage.RestoreData]
            j, = [i for i, step in enumerate(plan.steps) if type(step) is outage.StopData]
            self.assertFalse(any(isinstance(step, owners.DataStep) for step in plan.steps[j:i]))
            self.assertTrue(plan.steps[i].pending)
            previous, retry = plan.steps[i+1:i+3]
            self.assertIs(type(previous), owners.DataStep)
            drop = plan.steps[j].command == "dropIndexes"
            expected, bad = (model.BOTH, model.BASE) if drop else (model.BASE, model.BOTH)
            check(previous.expect, self.listing(previous, expected), {})
            with self.assertRaises(Violation):
                check(previous.expect, self.listing(previous, bad), {})
            self.assertEqual(retry.request["indexes"], [model.RANK.specification()])
            self.assertIn(model.RECOVER, retry.rules)
            self.assertEqual(len([s for s in plan.steps[i:] if owner_indexes.LIST in s.rules]), 2 if drop else 1)
            self.assertEqual(plan.steps[-1].command, "find")
            for k in (i, j-1, i+1):
                altered = replace(plan, steps=plan.steps[:k] + plan.steps[k+1:])
                with self.assertRaisesRegex(ValueError, "two-shard"):
                    contract.validate([altered], contract.rulebook())

    def test_each_outage_has_a_private_deployment_and_only_one_interruption(self):
        groups = list(run.deployments(run.selected(model.SUITE, None)))
        self.assertEqual(len(groups), 4)
        for profile, (bootstrap, plan) in groups:
            self.assertEqual((profile, bootstrap), (replica.SHARDS, owners.bootstrap()))
            deployment = Mock(profile=profile, port=22051, router_port=22052, data_port=22053)
            report = run.empty_counts()
            with patch.object(wire, "connect", side_effect=nullcontext), patch.object(wire, "exchange") as exchange:
                run.execute("durable", [plan], deployment, report, None)
            self.assertEqual(report["passedHistories"], 1)
            expected = [call(restore=False)]
            if plan in model.histories(restore=True):
                expected.append(call(restore=True))
            self.assertEqual(deployment.transition_data.call_args_list, expected)
            for step, invocation in zip(plan.steps, exchange.call_args_list, strict=True):
                port = 22053 if isinstance(step, owners.DataStep) else 22051 if step.on_member else 22052
                self.assertEqual(invocation.args[0], port)
