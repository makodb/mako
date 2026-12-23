import unittest

from mongo80 import applier_tasks as tasks, collection_move
from mongo80.terms import Long, Unsupported


class OplogApplier(unittest.TestCase):
    def test_only_submit_uses_the_declared_limit(self):
        for plan, count in zip(list(tasks.histories())[2:], (Long(1), 256), strict=True):
            changed, = [s for s in plan.steps if tasks.OPTION in s.request]
            self.assertEqual(changed.request[tasks.OPTION], count)
            self.assertIn("applier.tasks", changed.rules)
            if changed.command == "moveCollection":
                self.assertEqual(changed.start_before, 4)
                self.assertIs(type(changed.request[tasks.OPTION]), Long)
        for value in (False, 1.0, -1, 0, 257):
            with self.assertRaises(Unsupported):
                tasks.submit(collection_move.move(), value)

    def test_each_rejection_is_followed_by_placement_checks(self):
        for plan in (tasks.moving(), tasks.unsharding()):
            errors = [i for i, s in enumerate(plan.steps) if "applier.invalid" in s.rules]
            self.assertEqual([plan.steps[i].expect.fields["code"].value for i in errors], [2, 2, 14])
            for i in errors:
                self.assertEqual(plan.steps[i+1].command, "aggregate")
