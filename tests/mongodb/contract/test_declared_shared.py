"""Typed request metadata remains on its designated connection."""

from dataclasses import replace
import unittest

from mongo80 import declared_shared as types, participant_options, placement_versions, request_metadata, shared_arguments
from mongo80.fields import values
from mongo80.option_pairs import malformed
from mongo80.terms import Number
import run


class SharedArgumentFields(unittest.TestCase):
    def test_only_the_seven_common_reads_have_the_alternate_row_check(self):
        cases = [s for module in (shared_arguments, request_metadata)
                 for p in module.histories() for s in p.steps if types.METADATA in s.rules]
        self.assertEqual(len(cases), 7)
        for step in cases:
            self.assertEqual(step.review.rule, "declaration.common_read")
            _, expected = request_metadata.reading(step.request["$db"])
            self.assertEqual(step.review.expect, expected)
            self.assertIn("cursor", step.expect.absent)

    def test_fifteen_singular_substitutions_on_the_original_endpoint(self):
        counts = {types.METADATA: 0, types.VERSION: 0, types.PARTICIPANT: 0}
        paths = [*types.READS, "$oplogQueryData", "databaseVersion", "shardVersion", placement_versions.REQUEST,
                 "nsInfo[].databaseVersion", "nsInfo[].shardVersion", participant_options.CONTINUE,
                 "coordinator", participant_options.COUNTER]
        for module in (shared_arguments, placement_versions, request_metadata, participant_options):
            for plan in module.histories():
                for i, step in enumerate(plan.steps):
                    relevant = set(step.rules).intersection(counts)
                    if not relevant:
                        continue
                    key, = relevant
                    counts[key] += 1
                    valid = next(s for s in plan.steps[i + 1:] if set(s.rules).isdisjoint(counts))
                    path, = [p for p in paths if len(values(valid.request, p)) == 1
                             and step.request == malformed(valid.request, p)]
                    paths.remove(path)
                    self.assertEqual(step.expect.fields["ok"], Number(0))
                    self.assertEqual(step.on_member, valid.on_member)
                    self.assertTrue(run.independent_tail(plan, i + 1))
                    changes = list(plan.steps)
                    changes[i] = replace(step, on_member=not step.on_member)
                    self.assertFalse(run.independent_tail(replace(plan, steps=tuple(changes)), i + 1))
        self.assertEqual(counts, {types.METADATA: 7, types.VERSION: 5, types.PARTICIPANT: 3})
        self.assertFalse(paths)
