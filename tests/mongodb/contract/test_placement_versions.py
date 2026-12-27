from dataclasses import replace
import unittest

import contract
from mongo80 import placement_versions as pv
from mongo80.terms import Ref, Violation, check


class PlacementVersions(unittest.TestCase):
    def test_shard_versions_are_bound_and_reused_after_stale_read(self):
        plan = pv.versioned(True)
        first, second, third = [s for s in plan.steps if "versions.read" in s.rules]
        version = first.request["shardVersion"]
        self.assertEqual(set(version), {"e", "t", "v"})
        self.assertTrue(all(type(v) is Ref for v in version.values()))
        self.assertEqual(first, third)
        with self.assertRaises(Violation):
            check(second.expect, {"ok": 0, "code": 249, "errmsg": "stale"}, {})

    def test_unrelated_flush_target_is_forbidden(self):
        plan = pv.cache()
        steps = tuple(replace(s, request={**s.request, s.command: 1})
                      if s.command == "flushRouterConfig" else s for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "config member request"):
            contract.validate([replace(plan, steps=steps)], contract.rulebook())

    def test_cache_flush_does_not_reload_an_entry(self):
        empty, full, reduced, router = [s for s in pv.cache().steps if "versions.gossip" in s.rules]
        for step in (empty, router):
            self.assertIn(pv.GOSSIP, step.expect.absent)
        self.assertFalse(router.on_member)
        before = full.expect.fields[pv.GOSSIP].members
        self.assertEqual(len(before), 2)
        self.assertEqual(reduced.expect.fields[pv.GOSSIP].members, before[:1])
        self.assertNotEqual(before[0]["collectionVersion"], before[1]["collectionVersion"])
