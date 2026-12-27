"""Every negative layout request precedes the scheduled replacement."""

from dataclasses import replace
import unittest

from mongo80 import resharding_fields as layout
from mongo80.option_pairs import malformed
from mongo80.terms import Number
import run


class ReshardingDeclarations(unittest.TestCase):
    def test_wrong_type_preserves_catalog_and_data_before_the_next_command(self):
        self.assertEqual(sum(map(len, layout.TYPES.values())), 13)
        for mode, paths in layout.TYPES.items():
            plan = layout.submit(mode)
            receipt, = [s for s in plan.steps if s.command == "reshardCollection" and s.start_before]
            selected = [(i, s) for i, s in enumerate(plan.steps) if "declaration.reshard_" + mode in s.rules]
            for (i, bad), path in zip(selected, paths, strict=True):
                self.assertEqual(bad.request, malformed(receipt.request, path))
                self.assertEqual(bad.start_before, 0)
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                checks = plan.steps[i + 1:i + 6]
                self.assertEqual([s.command for s in checks],
                                 ["find", "listCollections", "listIndexes", "aggregate", "find"])
                self.assertIn("keys.persist", checks[0].rules)
                self.assertIn("keys.identify", checks[1].rules)
                self.assertIn("placement.distribution", checks[3].rules)
                self.assertFalse(run.independent_tail(plan, i + 1))

    def test_a_scheduled_commit_cannot_move_before_a_type_control(self):
        for mode in layout.TYPES:
            plan = layout.submit(mode)
            i = next(i for i, step in enumerate(plan.steps, 1) if step.command == "commitReshardCollection")
            self.assertTrue(layout.issued(plan, i))
            j = next(j for j, step in enumerate(plan.steps) if "declaration.reshard_" + mode in step.rules)
            for position in (j, j + 1):
                altered = replace(plan, steps=plan.steps[:position] + plan.steps[position + 1:])
                self.assertFalse(layout.issued(altered, i - 1))
