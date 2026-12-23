import unittest

from mongo80 import resharding_fields as layout
from mongo80.terms import Binary, Violation, check


class ReshardingFields(unittest.TestCase):
    def test_source_and_replacement_are_distinct_across_both_retries(self):
        plan = layout.submit("interval")
        started, = [s for s in plan.steps if "layout.replace" in s.rules]
        self.assertEqual(started.start_before, 3)
        self.assertEqual(started.request["collectionUUID"], layout.guard.CURRENT)
        original = Binary(b"x" * 16, 4)
        env = {layout.guard.CURRENT.name: original}
        replacement = Binary(b"y" * 16, 4)
        pos = plan.steps.index(started)

        def observe(step, identity):
            fields = step.expect.fields["cursor"].fields
            item = {"name": fields["firstBatch"][0].fields["name"], "info": {"uuid": identity}}
            check(step.expect, {"ok": 1, "cursor": {**fields, "firstBatch": [item]}}, env)

        with self.assertRaises(Violation):
            observe(plan.steps[pos+1], original)
        observe(plan.steps[pos+1], replacement)
        for i in (pos+2, pos+4):
            retry = plan.steps[i].request
            self.assertNotIn("collectionUUID", retry)
            self.assertEqual(retry["reshardingUUID"], started.request["reshardingUUID"])
            with self.assertRaises(Violation):
                observe(plan.steps[i+1], original)
            observe(plan.steps[i+1], replacement)

    def test_preset_rejection_and_complete_explicit_distribution_are_separate(self):
        for label, opts, code in layout.invalid():
            if label == "preset":
                self.assertEqual(code, 2)
                self.assertEqual(opts["_presetReshardedChunks"], [layout.PRESET])
        for plan in layout.active():
            self.assertFalse(any("_presetReshardedChunks" in s.request for s in plan.steps))
            chunk, = [s for s in plan.steps if s.request.get("find") == "chunks"]
            self.assertEqual(chunk.request["filter"], {"uuid": layout.NEXT})
