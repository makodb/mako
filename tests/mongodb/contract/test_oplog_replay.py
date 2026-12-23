import unittest
from dataclasses import replace

import contract
from mongo80 import oplog_replay as replay
from mongo80.terms import Violation, check


class OplogReplay(unittest.TestCase):
    def test_result_tracks_the_failed_attempt_and_the_surviving_prefix(self):
        plan = replay.conflict(True)
        step, read = plan.steps[-2:]
        fields = {"ok": 0, "code": 11000, "errmsg": "duplicate", "applied": 2, "results": [True, False]}
        check(step.expect, fields, {})
        for bad in ({"results": [True, True]}, {"results": [True, False, False]}, {"results": [1, 0]},
                    {"applied": 1}, {"code": 2}, {"ok": 1}):
            with self.assertRaises(Violation):
                check(step.expect, {**fields, **bad}, {})
        batch = read.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(batch, [replay.FIRST, {"_id": 2, "value": 20}])
        for mode in (False, True, None):
            upsert, read = replay.upsert(mode).steps[-2:]
            self.assertEqual(upsert.expect.fields["results"], [True, mode is not False])
            self.assertEqual(len(read.expect.fields["cursor"].fields["firstBatch"]), 1 if mode is False else 2)

    def test_no_entry_or_target_substitution(self):
        rules = contract.rulebook()
        for plan in replay.histories():
            self.assertEqual(plan.profile, "replica")
            step = plan.steps[-2]
            self.assertEqual((step.command, step.request["$db"]), ("applyOps", "admin"))
            self.assertTrue(all(e["ns"] == "catalog_" + plan.name + ".items"
                                for e in step.request["applyOps"]))
            extra = {"op": "i", "ns": "other.items", "o": {"_id": 1}}
            bad = replace(step, request={**step.request, "applyOps": [*step.request["applyOps"], extra]})
            for changed in (replace(plan, profile="standalone"),
                            replace(plan, steps=(*plan.steps[:-2], bad, plan.steps[-1]))):
                with self.assertRaisesRegex(ValueError, "restricted administration"):
                    contract.validate([changed], rules, "wire")
