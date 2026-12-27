"""Sample IDs and forwarded fields remain local to the private member."""

import unittest
from dataclasses import replace

import contract
from mongo80 import sample_markers as marks
from mongo80.option_pairs import malformed
from mongo80.terms import Number, Undefined


class SampleTypes(unittest.TestCase):
    def test_singular_inputs_and_fixed_member_controls(self):
        checked = 0
        for plan in (*marks.cases(), *marks.original_cases()):
            wrong = [s for s in plan.steps if any(k.startswith("declaration.") for k in s.rules)]
            if not wrong:
                continue
            i = plan.steps.index(wrong[-1]) + 1
            control = plan.steps[i]
            self.assertTrue(control.on_member)
            self.assertEqual(plan.steps[i - len(wrong):i], tuple(wrong))
            path = {"update": "updates[].", "delete": "deletes[].", "bulkWrite": "ops[]."}.get(control.command, "")
            inputs = [malformed(control.request, path + "sampleId")]
            if control.command in (*marks.WRITES, "bulkWrite"):
                inputs.extend(malformed(control.request, k) for k in (marks.QUERY, marks.COLLATION))
                if control.command != "delete":
                    inputs.extend(malformed(control.request, path + marks.ALLOW, v)
                                  for v in (None, Undefined(), "abc"))
            for bad, request in zip(wrong, inputs, strict=True):
                self.assertTrue(bad.on_member)
                self.assertEqual(bad.request, request)
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                checked += 1
            self.assertFalse(plan.steps[-1].on_member)
            self.assertEqual(plan.steps[-1].command, "find")
        self.assertEqual(checked, 25)

    def test_marked_rejection_cannot_move_to_the_router(self):
        plan = marks.cases()[0]
        steps = tuple(replace(s, on_member=False) if "declaration.sample_uuid" in s.rules else s
                      for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "sample"):
            contract.validate([replace(plan, steps=steps)], contract.rulebook())
