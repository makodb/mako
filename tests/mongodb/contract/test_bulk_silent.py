from dataclasses import replace
import unittest

import bsoncodec
import contract
from mongo80 import bulk_silent as b, stable_client
from mongo80.terms import ObjectId, Unsupported, Violation, check


class UnacknowledgedLimit(unittest.TestCase):
    def test_effective_bson_includes_the_key(self):
        for mode in ("generated", "supplied", "replace"):
            for boundary, excess in (("equal", 0), ("over", 1)):
                row, expected = b.vector(mode, boundary)
                if mode == "generated":
                    self.assertNotIn("_id", row)
                    row = {"_id": ObjectId(bytes(12)), **row}
                self.assertEqual(len(bsoncodec.encode(row)), expected)
                self.assertEqual(expected, b.BSON + excess)
                plan = b.history(mode, boundary)
                call = plan.steps[2]
                self.assertEqual(call.request["writeConcern"], {"w": 0})
                self.assertIs(call.expect.fields["success"], excess == 0)
                self.assertEqual(len(call.expect.fields["events"]), 1 - excess)
                self.assertIn("result", call.expect.absent)
        with self.assertRaises(Unsupported):
            b.vector("supplied", "original")

    def test_removed_prose_fixture_is_driver_specific(self):
        for mode, cost in (("generated", 30), ("replace", 13)):
            row, size = b.vector(mode, "original")
            self.assertEqual(row["a"].size, b.BSON)
            self.assertEqual(size, b.BSON + cost)
            plan, = stable_client.ordinary([b.history(mode, "original")])
            call = plan.steps[2]
            self.assertIsNone(call.command)
            diagnostic = call.expect.fields["exception"].fields["message"]
            check(diagnostic, f"of size: {size}, exceeding maxBsonObjectSize: {b.BSON}", {})
            with self.assertRaises(Violation):
                check(diagnostic, f"of size: {size - 1}, exceeding maxBsonObjectSize: {b.BSON}", {})
            with self.assertRaisesRegex(ValueError, "invalid unacknowledged size"):
                contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook(), "client")
