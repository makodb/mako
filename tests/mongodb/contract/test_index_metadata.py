"""Compound key metadata is ordered. A scan omits the entire field."""

import unittest

from mongo80 import index_metadata as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


def result(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class Metadata(unittest.TestCase):
    def test_metadata_preserves_the_command_specific_projection(self):
        for plan, client in zip(cases.histories(), stable_client.ordinary(cases.clients()), strict=True):
            indexed = plan.name.endswith("compound")
            steps = [s for s in plan.steps if cases.RULE in s.rules]
            self.assertEqual(len(steps), 12)
            for i, step in enumerate(steps):
                self.assertEqual(step.command, "aggregate" if i % 2 else "find")
                self.assertEqual(step.request["hint"], cases.INDEX if indexed else {})
                self.assertEqual(all("c" in r for r in result(step)), indexed)
            self.assertEqual(result(plan.steps[-1]), plan.steps[0].request["documents"])
            for step, call in zip(plan.steps, client.steps, strict=True):
                self.assertIn(cases.CLIENT, call.rules)
                reply = call.expect.fields["reply"]
                if cases.RULE in step.rules:
                    self.assertTrue(same_pattern(result(step), reply.fields["cursor"].fields["firstBatch"]))
            for i, fields in enumerate([{"a"}, {"b"}, {"_id"}, {"a", "b"}, {"_id", "a", "b"}]):
                find, aggregate = steps[i * 2:i * 2 + 2]
                self.assertEqual(set(result(find)[0]) - {"c"}, fields)
                other = (set() if i == 3 else {"_id"}) if i >= 3 else fields
                self.assertEqual(set(result(aggregate)[0]) - {"c"}, other)
            for step in steps[-2:]:
                self.assertEqual([r["_id"] for r in result(step)], [1, 2, 3])

    def test_reordered_key_and_fabricated_metadata(self):
        indexed, scan = cases.histories()
        row = {"a": 30, "c": {"a": 30, "b": "z"}}
        check(result(indexed.steps[2]), [row], {})
        with self.assertRaises(Violation):
            check(result(indexed.steps[2]), [{"a": 30, "c": {"b": "z", "a": 30}}], {})
        with self.assertRaises(Violation):
            check(result(scan.steps[1]), [row], {})
        event, = next(cases.clients()).steps[2].expect.fields["events"]
        with self.assertRaises(Violation):
            check(event["command"].fields["hint"], {"b": 1, "a": 1}, {})
