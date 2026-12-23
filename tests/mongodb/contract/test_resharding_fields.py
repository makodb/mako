from dataclasses import replace
import unittest

import contract
import run

from mongo80 import resharding_fields as layout
from mongo80.terms import Binary, Violation, check


class ReshardingFields(unittest.TestCase):
    def test_preset_is_effective_only_on_its_own_cluster(self):
        setup, plan = layout.controlled()
        profile = layout.replica.PRESET
        self.assertEqual([p.profile for p in (setup, plan)], [profile, profile])
        self.assertEqual(run.selected(layout.CONTROL, plan.name), [setup, plan])
        self.assertEqual(list(run.deployments([setup, plan])), [(profile, [setup, plan])])
        operation, = [s for s in plan.steps if "layout.control" in s.rules]
        self.assertNotIn("numInitialChunks", operation.request)
        self.assertEqual(operation.request["_presetReshardedChunks"], [layout.PRESET])
        other = replace(operation, request={**operation.request, "numInitialChunks": 1})
        for bad in (replace(plan, profile=layout.replica.ROUTER),
                    replace(plan, steps=tuple(other if s is operation else s for s in plan.steps))):
            with self.assertRaisesRegex(ValueError, "preset resharding"):
                contract.validate([bad], contract.rulebook())
        default, = [p for p in layout.histories() if any("layout.disabled" in s.rules for s in p.steps)]
        refused, = [s for s in default.steps if "layout.disabled" in s.rules]
        self.assertEqual(default.profile, layout.replica.ROUTER)
        self.assertNotIn("numInitialChunks", refused.request)
        with self.assertRaises(Violation):
            check(refused.expect, {"ok": 1}, {})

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
