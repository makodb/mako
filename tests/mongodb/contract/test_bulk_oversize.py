from dataclasses import replace
import unittest

import bsoncodec
import contract
from mongo80 import bulk_oversize as b, stable_client
from mongo80.terms import BulkOversize, Unsupported


class NoRoom(unittest.TestCase):
    def test_exact_document_and_namespace_vector(self):
        for field, prefix, char in (("namespace", b"contract.", b"c"), ("document", b"", b"b")):
            kind, data = bsoncodec.element(BulkOversize(field))
            self.assertEqual(kind, 2)
            self.assertEqual(int.from_bytes(data[:4], "little"), 48_000_001 + len(prefix))
            self.assertEqual(len(data), 48_000_005 + len(prefix))
            self.assertEqual(data[4:4 + len(prefix)], prefix)
            self.assertEqual(data.count(char, 4 + len(prefix)), 48_000_000)
            self.assertEqual(data[-1], 0)
            del data

    def test_limit_is_fixed_and_does_not_relax_ordinary_strings(self):
        from mongo80.terms import RepeatedText
        for args in (("namespace", 1), ("unknown",), ("document", 48_000_000.0)):
            with self.assertRaises(Unsupported):
                BulkOversize(*args)
        with self.assertRaises(Unsupported):
            RepeatedText("c", 48_000_000)

    def test_late_error_retains_the_full_prefix(self):
        from mongo80.terms import Long
        for plan in stable_client.ordinary(b.late(f) for f in ("document", "namespace")):
            hello, call, count = plan.steps
            self.assertEqual(call.request["repeatPrefix"], 100000)
            self.assertEqual(len(call.request["models"]), 2)
            self.assertTrue(call.expect.fields["exception"].fields["invalidArgument"])
            self.assertEqual(len(call.expect.fields["events"]), 1)
            self.assertEqual(call.expect.fields["result"]["insertedCount"], Long(100000))
            self.assertEqual(count.expect.fields["reply"].fields["n"].value, 100000)
            with self.assertRaisesRegex(ValueError, "invalid oversized"):
                contract.validate([replace(plan, steps=(hello, call))], contract.rulebook(), "client")

    def test_require_no_command_and_a_live_control(self):
        for plan in stable_client.ordinary(b.history(f) for f in ("document", "namespace")):
            hello, call, empty, insert, check = plan.steps
            self.assertIsNone(call.command)
            self.assertEqual(call.expect.fields["events"], [])
            self.assertIn("result", call.expect.absent)
            self.assertTrue(call.expect.fields["exception"].fields["invalidArgument"])
            self.assertEqual(empty.expect.fields["rows"], [])
            self.assertTrue(insert.expect.fields["success"])
            self.assertEqual(check.expect.fields["rows"], [{"_id": 9, "a": "b"}])
            with self.assertRaisesRegex(ValueError, "invalid oversized"):
                contract.validate([replace(plan, steps=(hello, call))], contract.rulebook(), "client")
