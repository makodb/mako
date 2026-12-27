"""Position uses the query match. Element projection inspects the selected image."""

import unittest

from mongo80 import array_images as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ArrayImages(unittest.TestCase):
    def test_position_and_rejected_update_leave_distinct_state(self):
        for plan, client in zip(cases.histories(), stable_client.ordinary(cases.clients()), strict=True):
            if plan.name == "array_image_pop":
                continue
            seed, reject, first, before, second, remove, end = plan.steps
            row, = seed.request["documents"]
            self.assertIn(cases.ERROR, reject.rules)
            self.assertIn("value", reject.expect.absent)
            self.assertEqual(rows(first), [row])
            self.assertEqual(rows(second), [{**row, "version": 1}])
            self.assertEqual(rows(end), [])
            expected = {"_id": 42, "version": 0, "a": [row["a"][1]]}
            self.assertEqual(before.expect.fields["value"], expected)
            self.assertEqual(remove.expect.fields["value"], {**expected, "version": 1})
            with self.assertRaises(Violation):
                check(before.expect.fields["value"], {**expected, "a": row["a"]}, {})
            with self.assertRaises(Violation):
                check(rows(first), rows(second), {})
            for command, call in zip(plan.steps[1::2], client.steps[1::2], strict=True):
                event, = call.expect.fields["events"]
                self.assertEqual(event["command"].fields["fields"], command.request["fields"])
                self.assertIn(cases.CLIENT, call.rules)
                if command is reject:
                    error = call.expect.fields["error"].fields
                    reply = call.expect.fields["reply"].fields
                    self.assertEqual(error["code"].name, reply["code"].name)
                else:
                    self.assertTrue(same_pattern(call.expect.fields["reply"], command.expect))

    def test_element_is_selected_after_each_pop(self):
        plan = list(cases.histories())[-1]
        _, pop, after, empty, stored, remove, end = plan.steps
        expected = {"_id": 1, "a": [{"x": 1, "y": 2}]}
        check(pop.expect.fields["value"], expected, {})
        self.assertEqual(rows(after), [expected])
        self.assertEqual(rows(stored), [{"_id": 1, "a": []}])
        for step in (empty, remove):
            self.assertEqual(step.expect.fields["value"], {"_id": 1})
            with self.assertRaises(Violation):
                check(step.expect.fields["value"], rows(stored)[0], {})
        self.assertEqual(rows(end), [])
