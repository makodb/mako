"""The three malformed Boolean fixtures must be isolated from each control."""

import unittest

from mongo80 import declared_boolean_writes as cases
from mongo80.option_pairs import malformed
from mongo80.terms import Number, Timestamp, Undefined


class DeclaredBooleanWrites(unittest.TestCase):
    def test_one_replacement_per_control_including_nested_fields(self):
        paths = [(cases.stamp.OPTION, -2)] * 5 + [
            ("collation.backwards", -3), ("returnOnStart", -2), ("apiParameters.strict", -2),
            ("apiParameters.deprecationErrors", -2), ("settings.reject", 6)]
        clients = cases.histories(driver=True)
        for (path, i), raw, client in zip(paths, cases.histories(driver=False), clients, strict=True):
            valid = raw.steps[i]
            rejected = [n for n, s in enumerate(raw.steps) if {cases.STAMP, cases.CATALOG}.intersection(s.rules)]
            for n, value in zip(rejected, (None, Undefined(), "abc"), strict=True):
                step = raw.steps[n]
                self.assertEqual(step.command, valid.command)
                self.assertEqual(step.request, malformed(valid.request, path, value))
                self.assertNotEqual(step.request, valid.request)
                self.assertEqual(step.expect.fields["ok"], Number(0))
                self.assertIs(client.steps[n].expect.fields["success"], False)

    def test_unchanged_before_write_and_timestamp_preservation(self):
        for verb in cases.WRITES:
            plan = cases.write(verb, "w")
            seed = [] if verb == "insert" else plan.steps[0].request["documents"]
            for read in plan.steps[-7:-2:2]:
                self.assertEqual(read.command, "find")
                self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], seed)
            self.assertIs(plan.steps[-2].request[cases.stamp.OPTION], True)
            rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            if verb == "delete":
                self.assertEqual(rows, [cases.legacy.TWO])
            else:
                self.assertTrue(any(Timestamp(0) in row.values() for row in rows))

    def test_hash_binding_prevents_independent_recovery(self):
        for plan in (*cases.histories(driver=False), *cases.histories(driver=True)):
            if plan.name.endswith("_reject"):
                self.assertFalse(cases.independent(plan, 7))
                self.assertTrue(cases.independent(plan, 5))
