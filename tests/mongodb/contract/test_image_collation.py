"""Check inheritance, explicit overrides and image timing under each comparison model."""

import unittest

from mongo80 import collated_projections, image_collation as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ImageCollation(unittest.TestCase):
    def test_full_projection_and_selected_image(self):
        plans = list(cases.histories())
        self.assertEqual(len(plans), 6)
        for plan, client, source in zip(plans, stable_client.ordinary(cases.clients()),
                                        collated_projections.cases(), strict=True):
            name, default, inputs, spec, modes = source
            self.assertEqual(plan.name, "image_collation_" + name)
            start = 2 if default else 1
            self.assertEqual(len(plan.steps), start + len(modes) * 5)
            self.assertEqual(len(plan.steps), len(client.steps))
            for i, mode in enumerate(modes):
                pos = start + i * 5
                read, old, first, new, second = plan.steps[pos:pos + 5]
                for raw, call in zip((read, old, new), (client.steps[pos], client.steps[pos + 1],
                                                        client.steps[pos + 3]), strict=True):
                    self.assertIn(cases.RULE, raw.rules)
                    self.assertIn(cases.CLIENT, call.rules)
                    event, = call.expect.fields["events"]
                    command = event["command"]
                    self.assertEqual(command.fields.get("collation"), mode)
                    self.assertEqual("collation" in command.absent, mode is None)
                    if raw is read:
                        self.assertTrue(same_pattern(rows(raw), call.expect.fields["rows"]))
                    else:
                        self.assertTrue(same_pattern(raw.expect, call.expect.fields["reply"]))
                base = rows(read)[0]
                self.assertTrue(same_pattern(old.expect.fields["value"], base))
                self.assertTrue(same_pattern(new.expect.fields["value"], {**base, "marker": 2 * i + 2}))
                for step, version in ((first, 2 * i + 1), (second, 2 * i + 2)):
                    self.assertEqual(rows(step), [{**inputs[0], "version": version}, *inputs[1:]])

    def test_inherited_equality_and_simple_override_disagree(self):
        case, digits, search, sets, scope, accent = cases.histories()
        def values(plan, field):
            return [s.expect.fields["value"][field] for s in plan.steps
                    if s.command == "findAndModify" and not s.request.get("new")]
        self.assertEqual(values(case, "eq"), [True, True, False])
        self.assertEqual(values(digits, "cmp"), [1, -1])
        self.assertEqual(values(search, "first"), [3, 5])
        self.assertEqual(values(search, "byte"), [5, 5])
        self.assertEqual(values(sets, "same"), [True, True, False])
        self.assertEqual(values(scope, "branch"), ["folded", "folded", "binary"])
        self.assertEqual(values(accent, "accent"), [False, False, True, True, True])
        with self.assertRaises(Violation):
            image = case.steps[3].expect.fields["value"]
            check(image, {**image, "eq": False}, {})
