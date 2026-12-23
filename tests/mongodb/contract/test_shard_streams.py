import unittest

from mongo80 import shard_streams as shard
from mongo80.terms import Violation, check


class ShardStreams(unittest.TestCase):
    def test_parsing_cases_use_a_sharded_namespace(self):
        for plan in shard.invalid():
            test, = [i for i, s in enumerate(plan.steps) if "target.invalid" in s.rules]
            self.assertEqual([s.command for s in plan.steps[:test]], ["create", "shardCollection", "insert"])
            self.assertEqual(plan.steps[-1].command, "find")

    def test_only_selected_range_contributes_events(self):
        for plan in shard.paired():
            target, = [s.request[shard.OPTION]["shard"] for s in plan.steps if s.command == "aggregate"]
            selected = [9, 8] if target == shard.routing.SHARD else [11, 12]
            batches = [s.expect.fields["cursor"].fields["nextBatch"] for s in plan.steps if s.command == "getMore"]
            self.assertEqual([len(batch) for batch in batches], [1, 0, 1, 0])
            self.assertEqual([batch[0].fields["fullDocument"]["_id"] for batch in batches if batch], selected)
            rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["_id"] for r in rows], [0, 8, 9, 11, 12])

    def test_direct_setting_needs_specific_rejection_and_following_control_read(self):
        plan = shard.validation(True, "distinct")
        for i, step in enumerate(plan.steps):
            if "querySettings" not in step.request:
                continue
            self.assertEqual(plan.steps[i+1].command, step.command)
            self.assertNotIn("querySettings", plan.steps[i+1].request)
            for bad in ({"ok": 1}, {"ok": 0, "code": 14, "errmsg": "type"}):
                with self.assertRaises(Violation):
                    check(step.expect, bad, {})
