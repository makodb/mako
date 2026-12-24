"""Two-shard move controls retain exact catalog, routing and residence checks."""

from dataclasses import replace
import unittest

import contract
import driver
import ledger
import option_evidence
import run
from mongo80 import move_option_pairs as cases, owners, routing, stable_client
from mongo80.terms import BsonLimit, Violation, check


def batch(s):
    return s.expect.fields["cursor"].fields["firstBatch"]


class MoveOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_frozen_pairs_and_mandatory_checks(self):
        _, manual = ledger.options(self.raw)
        evidence = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, self.raw)
        self.assertEqual(evidence["totals"]["typePair"]["planned"], 13)
        self.assertEqual({r["path"] for r in evidence["options"] if "valuePair" in r}, {"to", "toShard"})
        for plan in self.raw + self.client:
            for i, step in enumerate(plan.steps, 1):
                if step.command not in cases.SCOPE:
                    continue
                fields = step.expect.fields
                rejected = fields["success"] is False if "success" in fields else "option.move_accept" not in step.rules
                self.assertEqual(run.independent_tail(plan, i), rejected)
                if rejected:
                    self.assertIn(plan.steps[i].command, ("aggregate", "find"))
                    self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), i))

    def test_initial_owners_and_exact_endpoints(self):
        for plan in self.raw:
            maps = [batch(s) for s in plan.steps if "option.move_layout" in s.rules]
            before, after = maps[0], maps[-1]
            self.assertTrue(all(rows == before for rows in maps[:-2]))
            self.assertEqual(maps[-2], after)
            self.assertEqual([r["shard"] for r in before], [routing.SHARD] * 3)
            interior = plan.name.endswith("inside")
            cuts = [0, 1, 11, 20] if interior else [0, 20]
            edges = [BsonLimit.MIN_KEY, *cuts, BsonLimit.MAX_KEY]
            for i, row in enumerate(after):
                self.assertEqual(row["min"], {"_id": edges[i]})
                self.assertEqual(row["max"], {"_id": edges[i + 1]})
                self.assertEqual(row["shard"], owners.SHARD if i == len(cuts) // 2 else routing.SHARD)
            with self.assertRaises(Violation):
                check(after, before, {})
            with self.assertRaises(Violation):
                check(after, [{**after[0], "max": after[-1]["max"]}, *after[1:]], {})

    def test_exclusive_residence_including_new_writes(self):
        for plan in self.raw:
            pairs = [(plan.steps[i + 1], plan.steps[i + 2]) for i, step in enumerate(plan.steps)
                     if "option.move_layout" in step.rules]
            donor, recipient = pairs[-1]
            self.assertTrue(donor.on_member)
            self.assertIs(type(recipient), owners.DataStep)
            present = [r["_id"] for r in batch(recipient)]
            expected = [1, 2, 4, 10] if plan.name.endswith("inside") else [0, 1, 4, 10, 11, 18, 19]
            self.assertEqual(present, expected)
            self.assertTrue(all(batch(s) == [] for _, s in pairs[:-2]))
            keys = [r["_id"] for r in batch(donor)] + present
            self.assertEqual(len(keys), len(set(keys)))
            self.assertEqual(sorted(keys), [r["_id"] for r in batch(plan.steps[-2])])
            self.assertIn(24, keys)

    def test_no_member_or_unserializable_inputs_in_c_batch(self):
        for plan in self.client:
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            self.assertTrue(any(s.command == "aggregate" for s in plan.steps))
            for s in plan.steps:
                self.assertNotEqual(s.request["command"].get("find"), "chunks")
        raw = self.raw[0]
        changed = replace(raw, steps=raw.steps[:-1])
        with self.assertRaisesRegex(ValueError, "invalid two-shard schedule"):
            contract.validate([changed], contract.rulebook(), "wire")
