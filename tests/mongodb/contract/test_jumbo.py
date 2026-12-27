from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import jumbo, owners, replica
from mongo80.terms import Binary, Long, Unsupported, Violation, check
import run
import wire


class JumboTests(unittest.TestCase):
    row = {"min": {"code": 4}, "max": {"code": 5}, "shard": "config"}

    def reply(self, *rows):
        return {"ok": 1, "cursor": {"id": Long(0), "ns": "config.chunks", "firstBatch": list(rows)}}

    def test_recover_the_original_uuid_and_the_correct_flag_after_both_flushes(self):
        original = Binary(b"a" * 16, 4)
        env = {jumbo.UUID.name: original}
        with self.assertRaises(Unsupported):
            jumbo.program("bounds", restart="running")
        for plan, marked in zip(jumbo.recovery(), (True, False)):
            steps = plan.steps
            start, = [i for i, step in enumerate(steps) if step.reopen_before]
            self.assertEqual(steps[start].preserve, (jumbo.UUID.name,))
            self.assertIs(type(steps[start-2]), owners.DataStep)
            self.assertTrue(steps[start-1].on_member)
            self.assertEqual([s.command for s in steps[start-2:start]], ["fsync"] * 2)
            off, identity, label = steps[start+5:start+8]
            self.assertEqual(steps[start-3], label)
            self.assertEqual(label, jumbo.observe(marked))
            self.assertEqual(any("jumbo.clear" in step.rules for step in steps[start:]), marked)
            for mode, active in (("full", False), ("off", True)):
                with self.assertRaises(Violation):
                    check(off.expect, {"ok": 1, "mode": mode, "inBalancerRound": active}, {})
            cursor = {"ns": "config.collections", "id": Long(0), "firstBatch": [{"uuid": original}]}
            check(identity.expect, {"ok": 1, "cursor": cursor}, env)
            cursor["firstBatch"] = [{"uuid": Binary(b"b" * 16, 4)}]
            with self.assertRaises(Violation):
                check(identity.expect, {"ok": 1, "cursor": cursor}, env)
            bad = replace(plan, steps=(*steps[:start-2], *steps[start-1:]))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())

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

    def test_mixed_cases_use_half_open_intervals_and_fresh_members(self):
        setup, plans = owners.bootstrap(), jumbo.mixed()
        self.assertEqual(list(run.deployment_groups([setup, *plans])),
                         [(replica.SHARDS, [setup, p]) for p in plans])
        with self.assertRaises(Unsupported):
            jumbo.neighbor(4)
        for plan, key in zip(plans[:2], (3, 5), strict=True):
            all_rows, routed, first, second = plan.steps[-4:]
            self.assertEqual(all_rows.expect.fields["cursor"].fields["firstBatch"],
                             [*jumbo.data(), {"_id": 16, "code": key}])
            for step in (routed, first, second):
                self.assertEqual(step.request["filter"], {"code": 4})
            self.assertEqual(routed.expect.fields["cursor"].fields["firstBatch"], jumbo.data())
            self.assertEqual(first.expect, routed.expect)
            self.assertTrue(first.on_member)
            self.assertIs(type(second), owners.DataStep)
            self.assertEqual(second.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(plan.steps.count(jumbo.observe(True, wait=True)), 1)
            self.assertEqual(plan.steps[-5], jumbo.observe(False))

    def test_imbalance_switches_only_with_range_size(self):
        steps = jumbo.threshold().steps
        self.assertFalse(any(s.command == "balancerStart" for s in steps))
        self.assertEqual([s.request["chunkSize"] for s in steps if s.command == "configureCollectionBalancing"],
                         [1, 2, 1])
        before, raised, lowered = [s for s in steps if s.command == "balancerCollectionStatus"]
        self.assertEqual(before, lowered)
        violation = {"ok": 1, "chunkSize": Long(1), "balancerCompliant": False,
                     "firstComplianceViolation": "chunksImbalance"}
        compliant = {"ok": 1, "chunkSize": 2, "balancerCompliant": True}
        check(before.expect, violation, {})
        check(raised.expect, compliant, {})
        check(before.expect, {**violation, "chunkSize": 1.0}, {})
        check(before.review.expect, violation, {})
        with self.assertRaises(Violation):
            check(before.review.expect, {**violation, "chunkSize": 1.0}, {})
        for step, extra in ((before, {"chunkSize": 1.5}), (before, {"balancerCompliant": True}),
                            (before, {"firstComplianceViolation": "draining"}),
                            (raised, {"firstComplianceViolation": None}), (raised, {"chunkSize": 1})):
            with self.assertRaises(Violation):
                check(step.expect, {**(violation if step == before else compliant), **extra}, {})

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
