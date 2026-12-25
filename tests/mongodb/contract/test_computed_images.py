"""Separate the selected image, its computed fields and stored collection contents."""

import unittest

from mongo80 import computed_images as cases, stable_client
from mongo80.terms import Violation, check


class ModifiedImages(unittest.TestCase):
    def setUp(self):
        self.wire = cases.history(driver=False)
        self.client, = stable_client.ordinary(cases.clients())

    def test_before_after_and_null_are_independent_of_readback(self):
        expected = (None, (1, 3), (1, 7), (2, 8), (2, 12), (2, 12), None, None, (4, 4), (4, 23))
        stored = [[3, 8], [5, 8], [7, 8], [7, 1], [7, 12], [7], [7], [7, 3], [7, 3, 4], [7, 3, 23]]
        pairs = zip(self.wire.steps[1::2], self.wire.steps[2::2], self.client.steps[1::2],
                    self.client.steps[2::2], expected, stored, strict=True)
        for i, (cmd, read, call, cursor, before, scores) in enumerate(pairs):
            self.assertIn(cases.RULE, cmd.rules)
            self.assertIn(cases.CLIENT, call.rules)
            event, = call.expect.fields["events"]
            self.assertEqual(event["command"].fields["let"], {"offset": 10+i})
            self.assertEqual(event["command"].fields["fields"], cmd.request["fields"])
            rows = read.expect.fields["cursor"].fields["firstBatch"]
            check(cursor.expect.fields["rows"], rows, {})
            self.assertEqual([r["score"] for r in rows], scores)
            self.assertTrue(all(set(r) <= {"score", "_id", "doc"} for r in rows))
            if not i:
                self.assertFalse(call.expect.fields["success"])
                self.assertIn("projection.parent", cmd.rules)
                self.assertIn("value", cmd.expect.absent)
                continue
            image = None
            if before is not None:
                key, score = before
                image = {"key": key, "original": score, "score": score + 10 + i, "trace": [score, 10 + i, None]}
                if score > 5:
                    image["level"] = "upper"
            for reply in (cmd.expect, call.expect.fields["reply"]):
                check(reply.fields["value"], image, {})
                with self.assertRaises(Violation):
                    check(reply.fields["value"], rows[-1], {})

    def test_collision_preserves_original_and_no_match_differs_from_upsert(self):
        setup, refusal, read = self.wire.steps[:3]
        check(read.expect.fields["cursor"].fields["firstBatch"], setup.request["documents"], {})
        with self.assertRaises(Violation):
            check(refusal.expect, {"ok": 1, "value": None}, {})
        gone, inserted = self.wire.steps[13:16:2]
        for s in (gone, inserted):
            self.assertIsNone(s.expect.fields["value"])
        self.assertEqual(gone.expect.fields["lastErrorObject"].fields["n"].value, 0)
        self.assertEqual(inserted.expect.fields["lastErrorObject"].fields["upserted"], 3)
