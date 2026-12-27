"""Explicit collection destinations and the two-shard consolidation boundary."""

from dataclasses import replace
import unittest

import contract
import driver
import ledger
import option_evidence
import run
from mongo80 import owners, recipient_option_pairs as cases, replica, routing, stable_client
from mongo80.terms import Millis, Number, Violation, check


class RecipientTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_two_pairs_and_required_destination(self):
        _, manual = ledger.options(self.raw)
        evidence = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, self.raw)
        self.assertEqual(evidence["totals"]["typePair"]["planned"], 2)
        self.assertEqual(evidence["totals"]["valuePair"]["planned"], 2)
        move, key = self.raw
        self.assertEqual([s.request.get("toShard") for s in move.steps if s.command == "moveCollection"][1:],
                         ["unregistered", None, owners.SHARD])
        self.assertEqual([s.request.get("toShard") for s in key.steps if s.command == "unshardCollection"][1:],
                         ["unregistered", owners.SHARD])
        for p in self.raw + self.client:
            self.assertEqual(p.profile, replica.SHARDS)
            self.assertTrue(contract.long_replacement(p))
            for i, s in enumerate(p.steps, 1):
                if s.command in cases.SCOPE:
                    f = s.expect.fields
                    error = f.get("ok") == Number(0) or f.get("success") is False
                    self.assertEqual(run.independent_tail(p, i), error)
                    altered = replace(p, steps=p.steps[:-1])
                    self.assertFalse(run.independent_tail(altered, i))

    def test_both_clocks_exclude_every_earlier_rejection(self):
        for plan in self.raw + self.client:
            i, j = [k for k, s in enumerate(plan.steps) if s.command == "hello"]
            self.assertEqual(j, i + 2)
            self.assertIn(plan.steps[i + 1].command, cases.SCOPE)
            a, b = (plan.steps[k].expect for k in (i, j))
            if plan in self.client:
                self.assertEqual(driver.command_timeout(plan), 600)
                self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
                a, b = (x.fields["reply"] for x in (a, b))
            env = {}
            reply = {"ok": 1, "msg": "isdbgrid"}
            check(a, {**reply, "localTime": Millis(81)}, env)
            with self.assertRaises(Violation):
                check(b, {**reply, "localTime": Millis(300080)}, env)
            check(b, {**reply, "localTime": Millis(300081)}, env)

    def test_consolidation_keeps_foreign_rows_and_enforces_global_uniqueness(self):
        plan = self.raw[1]
        layouts = [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps
                   if "option.move_layout" in s.rules]
        self.assertEqual(len(layouts), 3)
        for rows in layouts:
            self.assertEqual([r["shard"] for r in rows], [routing.SHARD, owners.SHARD, routing.SHARD])
        submit, = [s for s in plan.steps if "reshape.free" in s.rules]
        self.assertEqual(submit.request["indexes"], [{"name": "label_only", "key": {"label": 1}, "unique": True}])
        *_, rejected = [s for s in plan.steps if s.command == "insert"]
        self.assertEqual(rejected.expect.fields["n"], Number(0, True))
        recipient, donor = plan.steps[-2:]
        self.assertIs(type(recipient), owners.DataStep)
        self.assertTrue(donor.on_member)
        self.assertEqual(donor.expect.fields["cursor"].fields["firstBatch"], [])
        keys = [row["_id"] for row in recipient.expect.fields["cursor"].fields["firstBatch"]]
        self.assertEqual(keys, [-7, -1, 0, 1, 4, 10, 11, 19, 20, 21, 24, 35])
