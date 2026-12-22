from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, partition_cleanup as model, replica
from mongo80.terms import Millis, Unsupported, Violation, check
from test_partition_distribution import metrics


def distributions(plan):
    return [metrics(s) for s in plan.steps if "distribution.uniform" in s.rules]


class ManualCleanupTests(unittest.TestCase):
    def test_chunk_option_controls_only_moved_range(self):
        for mode, orphans in (("default", 6), ("defer", 6), ("block", 0)):
            plan = model.program(mode)
            cmd, = [s.request for s in plan.steps if model.CHUNK in s.rules]
            self.assertIs(cmd.get("_waitForDelete"), {"default": None, "defer": False, "block": True}[mode])
            initial, after = distributions(plan)
            self.assertEqual(initial["config"], after["config"])
            self.assertEqual(initial["config"]["numOwnedDocuments"], 5)
            self.assertEqual(initial["config"]["numOrphanedDocs"], orphans)
            self.assertEqual(initial["east"]["numOwnedDocuments"], 6)
            self.assertEqual(after["east"]["numOwnedDocuments"], 7)
            self.assertEqual(after["east"]["numOrphanedDocs"], 0)

    def test_nonblocking_ranges_accumulate_independently_of_ownership(self):
        for mode, counts in (("mixed", [6, 6, 6, 9]), ("successive", [6, 6, 8, 11])):
            snapshots = distributions(model.program(mode))
            self.assertEqual([s["config"]["numOrphanedDocs"] for s in snapshots], counts)
            self.assertEqual([s["config"]["numOwnedDocuments"] for s in snapshots], [5, 5, 3, 0])
            self.assertEqual([s["east"]["numOwnedDocuments"] for s in snapshots], [6, 7, 9, 12])
            self.assertEqual(snapshots[-1]["config"]["ownedSizeBytes"], 0)

    def test_cleanup_uses_the_delay_at_migration_and_preserves_other_rows(self):
        for plan, size in zip(model.timed(), (6, 3), strict=True):
            first, second, cleaned = distributions(plan)
            self.assertEqual(first["config"]["numOrphanedDocs"], size)
            self.assertEqual(first["config"], second["config"])
            self.assertEqual(second["east"], cleaned["east"])
            self.assertEqual(cleaned["config"]["numOwnedDocuments"], 11 - size)
            self.assertEqual(cleaned["config"]["numOrphanedDocs"], 0)
            self.assertEqual(cleaned["config"]["orphanedSizeBytes"], 0)
            clocks = [s for s in plan.steps if model.WINDOW in s.rules]
            self.assertTrue(all(s.on_member for s in clocks))
            env = {}
            check(clocks[0].expect, {"ok": 1, "localTime": Millis(0)}, env)
            for step in clocks[1:-1]:
                check(step.expect, {"ok": 1, "localTime": Millis(14999)}, env)
                for moment in (15000, -1):
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "localTime": Millis(moment)}, env)
            check(clocks[-1].expect, {"ok": 1, "localTime": Millis(15000)}, env)
            with self.assertRaises(Violation):
                check(clocks[-1].expect, {"ok": 1, "localTime": Millis(14999)}, env)

    def test_reject_unregistered_cleanup_and_keep_every_move_private(self):
        setup = owners.bootstrap()
        plans = model.histories()
        self.assertEqual(list(run.deployments([setup, *plans])), [(replica.SHARDS, [setup, p]) for p in plans])
        plan = plans[0]
        bad = replace(plan, steps=tuple(s for s in plan.steps if "manual.retained" not in s.rules))
        with self.assertRaisesRegex(ValueError, "two-shard"):
            contract.validate([bad], contract.rulebook())
        with self.assertRaises(Unsupported):
            model.program(model.BLOCK, cleanup=True)
        with self.assertRaises(Unsupported):
            model.program("other")
