"""Each malformed statement must be rejected before a visible mutation."""

import unittest

from mongo80 import declared_writes as cases, legacy_fields as legacy
from mongo80.terms import Binary, Number
import release_inputs


class WriteDeclarations(unittest.TestCase):
    def test_only_one_malformed_position(self):
        paths = [*cases.BULK, *(field for args in cases.LEGACY.values() for field in args)]
        plans = list(cases.histories(driver=False))
        self.assertEqual(len(plans), 8)
        for plan, path in zip(plans, paths, strict=True):
            _, bad, before, valid, after = plan.steps
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertEqual(list(release_inputs.occurrences(bad.request, path)), [Binary(b"wrong")])
            key = path.split(".")[0].removesuffix("[]")
            self.assertEqual({**bad.request, key: valid.request[key]}, valid.request)
            self.assertEqual(before.expect.fields["cursor"].fields["firstBatch"], [legacy.ONE, legacy.TWO])
            self.assertEqual(before.request, after.request)
            self.assertNotEqual(before.expect, after.expect)
            self.assertFalse(valid.sequence)

    def test_descending_selection_and_missing_key_upsert(self):
        for path in cases.BULK:
            _, _, _, valid, after = cases.bulk_steps("bulk_sample", path)
            rows = after.expect.fields["cursor"].fields["firstBatch"]
            result, = valid.expect.fields["cursor"].fields["firstBatch"].members
            if path == "ops[].upsert":
                self.assertEqual(rows, [legacy.ONE, legacy.TWO, {"_id": 3, "x": 9}])
                self.assertEqual(result.fields["upserted"], {"_id": 3})
                self.assertEqual(valid.expect.fields["nMatched"], 0)
            else:
                self.assertEqual(rows, [legacy.ONE, {"_id": 2, "x": 3}])
                self.assertIn("upserted", result.absent)
                self.assertEqual(valid.expect.fields["nMatched"], 1)

    def test_monitored_errors_and_two_complete_reads(self):
        plans = list(cases.histories(driver=True))
        self.assertEqual(len(plans), 8)
        for plan in plans:
            _, error, before, valid, after = plan.steps
            self.assertFalse(error.expect.fields["success"])
            self.assertTrue(valid.expect.fields["success"])
            self.assertEqual((before.command, after.command), ("find", "find"))
            self.assertEqual(before.request, after.request)
            self.assertNotEqual(before.expect, after.expect)
