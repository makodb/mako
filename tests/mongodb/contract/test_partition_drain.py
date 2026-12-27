from dataclasses import replace
from itertools import product
import unittest
from unittest.mock import patch

import contract
import run
import wire
from mongo80 import owners, partition_drain as model, replica
from mongo80.terms import Long, Unsupported, Violation, check
from test_partition_distribution import metrics


def reply(*shards):
    return {"ok": 1, "cursor": {"id": Long(0), "ns": "config.chunks",
                                "firstBatch": [{"shard": name} for name in shards]}}


class PartitionDrainTests(unittest.TestCase):
    def test_permitted_progress_is_a_subset_of_the_initial_donor_ranges(self):
        for layout, initial in model.LAYOUTS.items():
            step = model.migrated(layout)
            for names in product(("config", "east"), repeat=3):
                value = reply(*names)
                if "config" not in names:
                    check(step.expect, value, {})
                    with self.assertRaises(Violation):
                        check(step.pending, value, {})
                    continue
                with self.assertRaises(Violation):
                    check(step.expect, value, {})
                if any(a == "east" and b != "east" for a, b in zip(initial, names)):
                    with self.assertRaises(Violation):
                        check(step.pending, value, {})
                else:
                    check(step.pending, value, {})
            for wrong in (reply(), reply("east", "east"), reply("west", "east", "config"),
                          reply("east", "east", "east", "east")):
                for predicate in (step.expect, step.pending):
                    with self.assertRaises(Violation):
                        check(predicate, wrong, {})

    def test_wait_budget_does_not_restart_after_one_interval(self):
        first = reply("config", "east", "config")
        second = reply("east", "east", "config")
        with patch("wire.observe", side_effect=[first, second]), patch("wire.time.sleep"), \
                patch("wire.time.monotonic", side_effect=[0, 80, 120]), \
                self.assertRaisesRegex(TimeoutError, "ranges remain"):
            wire.exchange(None, 1, model.migrated("both"), {})

    def test_only_original_donor_rows_are_retained(self):
        for layout in model.LAYOUTS:
            plan = model.program(layout)
            before, moved, changed = [metrics(s) for s in plan.steps if "distribution.uniform" in s.rules]
            count = before["config"]["numOwnedDocuments"]
            self.assertEqual(count, {"left": 2, "right": 3, "both": 5, "all": 11}[layout])
            self.assertEqual(moved["config"]["numOrphanedDocs"], count)
            self.assertEqual(before["config"]["ownedSizeBytes"], moved["config"]["orphanedSizeBytes"])
            self.assertEqual(moved["config"], changed["config"])
            self.assertEqual(moved["east"]["numOwnedDocuments"], 11)
            self.assertEqual(changed["east"]["numOwnedDocuments"], 12)
            self.assertEqual(moved["east"]["numOrphanedDocs"], 0)

    def test_cleanup_awaits_physical_deletion_and_recovery_preserves_identity(self):
        plan = model.program("left", indexed=True, cleanup=True)
        _, after, written = [metrics(s) for s in plan.steps if "distribution.uniform" in s.rules]
        self.assertEqual(set(after), {"east"})
        self.assertEqual(set(written), {"east"})
        first, second = [step for step in plan.steps if step.command == "cleanupOrphaned"]
        self.assertEqual(first, model.short_wait())
        self.assertNotIn("maxTimeMS", second.request)
        self.assertEqual(second.request["cleanupOrphaned"], model.NAMESPACE)
        plan = model.recovery()
        boundary, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        self.assertEqual(plan.steps[boundary].preserve, ("partitionId",))
        self.assertTrue(any(model.ROWS in s.rules for s in plan.steps[boundary:]))
        with self.assertRaises(Unsupported):
            model.program("left", cleanup=True, restart=True)

    def test_no_substitutions_in_paired_profiles(self):
        plans = [*model.histories(), model.recovery()]
        setup = owners.bootstrap()
        self.assertEqual(list(run.deployments([setup, *plans])),
                         [(replica.SHARDS, [setup, p]) for p in plans])
        plan = plans[0]
        altered = replace(plan, steps=tuple(model.migrated("all") if model.WAIT in s.rules else s
                                           for s in plan.steps))
        with self.assertRaisesRegex(ValueError, "two-shard"):
            contract.validate([altered], contract.rulebook())
