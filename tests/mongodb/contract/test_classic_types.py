import unittest

from mongo80 import classic_types as t
from mongo80.terms import Violation, check
import bsoncodec
import conditional
import published_classic_types as audit
import sources


class EncryptionTypeTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_automatic_type_obligations(self):
        rows = [r for r in sources.rows("conditional") if r["model"] == "classic_types"]
        self.assertEqual(rows, list(audit.cases(self.inputs)))
        self.assertEqual(len(rows), 18)
        self.assertEqual(sum(len(list(conditional.operation_sites(row))) for row in rows), 66)
        mismatch, = [r for r in rows if "explicitHistory" not in r]
        self.assertEqual(mismatch["sourceDiscrepancy"], "declared-null-input-boolean")
        self.assertIs(mismatch["operations"][0]["arguments"]["document"]["encrypted_null"], True)
        self.assertIsNone(t.PUBLIC["null"])

    def test_exact_bson_types(self):
        for name, value in {**t.PUBLIC, **t.EXTRA}.items():
            encoded = bsoncodec.encode({"value": value})
            decoded = bsoncodec.decode(encoded)["value"]
            self.assertIs(type(decoded), type(value), name)
            check(value, decoded, {})
        with self.assertRaises(Violation):
            check(t.PUBLIC["symbol"], "test", {})
        with self.assertRaises(Violation):
            check(t.EXTRA["long"], 123, {})

    def test_subset_for_each_mode(self):
        for mode, plan in zip((False, True), t.histories(self.inputs), strict=True):
            errors = [s for s in plan.steps if t.REJECT in s.rules]
            closed, = [i for i, s in enumerate(plan.steps) if s.request["api"].endswith("encrypt_opts_destroy")]
            for i, step in enumerate(plan.steps):
                if step.request["api"].endswith("_decrypt"):
                    self.assertGreater(i, closed)
            self.assertEqual(len(errors), 5 if mode else 11)
            self.assertTrue(all(s.expect.fields["events"] == [] and "value" in s.expect.absent for s in errors))
            expected = {tag for tag in (*t.PUBLIC, *t.EXTRA) if not t.reason(tag, mode)}
            stored = plan.steps[-1].expect.fields["rows"].members
            self.assertEqual({row["_id"] for row in stored}, expected)
            self.assertEqual(len(stored), len(expected))
            self.assertEqual([item["value"].name for item in stored], ["type_" + r["_id"] for r in stored])
