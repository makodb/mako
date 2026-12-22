from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import jumbo, owners, replica
from mongo80.terms import Long, Unsupported, Violation, check
import run
import wire


class JumboTests(unittest.TestCase):
    row = {"min": {"code": 4}, "max": {"code": 5}, "shard": "config"}

    def reply(self, *rows):
        return {"ok": 1, "cursor": {"id": Long(0), "ns": "config.chunks", "firstBatch": list(rows)}}

    def test_indivisible_range_exceeds_both_thresholds(self):
        rows = jumbo.data()
        self.assertEqual(len({row["_id"] for row in rows}), len(rows))
        self.assertEqual({row["code"] for row in rows}, {4})
        lower = sum(row["payload"].size for row in rows)
        self.assertGreater(lower, 3 * jumbo.MIB)
        self.assertGreater(len(rows), 2 * jumbo.MIB / (lower / len(rows)))
        with self.assertRaises(Unsupported):
            jumbo.program("both")
        with self.assertRaises(Unsupported):
            jumbo.observe(False, wait=True)

    def test_wait_permits_only_the_exact_unmarked_interval(self):
        step = jumbo.observe(True, wait=True)
        marked = {**self.row, "jumbo": True}
        check(step.expect, self.reply(marked), {})
        with self.assertRaises(Violation):
            check(step.pending, self.reply(marked), {})
        for plain in (self.row, {**self.row, "jumbo": False}):
            check(step.pending, self.reply(plain), {})
            with self.assertRaises(Violation):
                check(step.expect, self.reply(plain), {})
        for rows in ([], [marked, marked], [{**self.row, "jumbo": 1}], [{**self.row, "jumbo": None}],
                     [{**marked, "shard": "east"}], [{**marked, "max": {"code": 6}}]):
            for pattern in (step.expect, step.pending):
                with self.assertRaises(Violation):
                    check(pattern, self.reply(*rows), {})
        replies = [self.reply(self.row), self.reply(marked)]
        with patch.object(wire, "observe", side_effect=replies) as see, patch("wire.time.sleep"):
            wire.exchange(None, 1, step, {})
            self.assertEqual(see.call_count, 2)
        with patch.object(wire, "observe", return_value=self.reply(self.row)), \
                patch("wire.time.monotonic", side_effect=[0, 121]), self.assertRaisesRegex(TimeoutError, "jumbo"):
            wire.exchange(None, 1, step, {})

    def test_no_credit_for_unobserved_clear_and_each_deployment_is_fresh(self):
        plans = jumbo.histories()
        setup = owners.bootstrap()
        self.assertEqual(list(run.deployment_groups([setup, *plans])),
                         [(replica.SHARDS, [setup, p]) for p in plans])
        for p, selectors in zip(plans, (["bounds"], ["find", "bounds"])):
            positions = [i for i, step in enumerate(p.steps) if "jumbo.clear" in step.rules]
            self.assertEqual(len(positions), len(selectors))
            for i, option in zip(positions, selectors):
                self.assertEqual(set(p.steps[i].request), {"$db", "clearJumboFlag", option})
                self.assertEqual(p.steps[i-1], jumbo.observe(True))
                self.assertEqual(p.steps[i+1], jumbo.observe(False))
            self.assertEqual(p.steps.count(jumbo.observe(True, wait=True)), len(selectors))
            self.assertEqual(p.steps[-3].expect, p.steps[-2].expect)
            self.assertTrue(p.steps[-2].on_member)
            self.assertIs(type(p.steps[-1]), owners.DataStep)
            bad = replace(p, steps=tuple(s for s in p.steps if jumbo.WAIT not in s.rules))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())
