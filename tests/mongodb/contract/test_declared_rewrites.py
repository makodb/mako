"""Bucket rewrites and supplied upserts keep the same routing and framing."""

import unittest

from mongo80 import bucket_rewrites as br, supplied
from mongo80.option_pairs import malformed
from mongo80.terms import Number, Undefined


class RewriteFields(unittest.TestCase):
    def test_framing_and_initial_state_for_supplied_upserts(self):
        for bulk in (False, True):
            path = ("ops" if bulk else "updates") + "[].upsertSupplied"
            for sequence in (False, True):
                original = supplied.plan(bulk, "insert", sequence)
                tested = supplied.field_types(original)
                self.assertEqual(tested.steps[6:], original.steps)
                control = original.steps[0]
                for i, value in enumerate((None, Undefined(), "abc")):
                    bad, read = tested.steps[2 * i:2 * i + 2]
                    self.assertEqual(bad.request, malformed(control.request, path, value))
                    self.assertEqual(bad.sequence, control.sequence)
                    self.assertEqual(bad.expect.fields["ok"], Number(0))
                    self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [])

    def test_private_rewrite_keeps_namespace_and_logical_index(self):
        for p in (br.write("insert"), br.write("update"), br.write("delete"), br.write("findAndModify"), br.bulk()):
            negative = br.field_types(p).steps[-5:-2]
            control = p.steps[-2]
            path = "nsInfo[]." + br.FLAG if control.command == "bulkWrite" else br.FLAG
            for bad, value in zip(negative, (None, Undefined(), "abc"), strict=True):
                self.assertEqual(bad.request, malformed(control.request, path, value))
                self.assertTrue(bad.on_member)
        steps = br.field_types(br.indexed()).steps
        before, rejected, after, valid = steps[-6:-2]
        self.assertEqual(before, after)
        self.assertFalse(after.on_member)
        self.assertEqual(rejected.request, malformed(valid.request, br.FLAG))
