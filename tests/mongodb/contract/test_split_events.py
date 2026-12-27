import unittest

import bsoncodec
import contract
from mongo80 import stream_split as split
from mongo80.terms import Long, RepeatedText, Unsupported, Violation, check
import sources


def readers(plan, rule):
    return [step.expect.fields["cursor"].fields["nextBatch"][0] for step in plan.steps if rule in step.rules]


class SplitTests(unittest.TestCase):
    def test_published_manual_shape_and_complete_bson_size(self):
        manual, _ = sources.rows("split_events")
        rows = readers(split.manual(), "split.images")
        self.assertEqual([r["splitEvent"] for r in rows], manual["fragments"])
        self.assertEqual(set(rows[0]) - {"_id", "splitEvent"},
                         {"fullDocument", "ns", "operationType", "documentKey", "wallTime", "clusterTime"})
        self.assertEqual(set(rows[1]), {"_id", "splitEvent", "fullDocumentBeforeChange"})
        self.assertEqual(set(rows[2]), {"_id", "splitEvent", "updateDescription"})
        before = rows[1]["fullDocumentBeforeChange"]
        after = rows[0]["fullDocument"]
        self.assertEqual([before["largeField"], after["largeField"]],
                         [RepeatedText(c, manual["size"]) for c in manual["chars"]])
        self.assertEqual(len(bsoncodec.encode(after)), manual["encoded"])
        self.assertEqual(rows[2]["updateDescription"].fields["updatedFields"]["largeField"], after["largeField"])

    def test_split_ordinal_total_and_token_are_checked_atomically(self):
        first, second = readers(split.projected(), "split.projected")
        self.assertEqual(set(first) - {"_id", "splitEvent"}, {"left", "right"})
        self.assertEqual(set(second) - {"_id", "splitEvent"}, {"large"})
        # Check the envelope on tiny fields to isolate protocol mutations.
        first = {**first, "left": "x", "right": "y"}
        second = {**second, "large": "z"}
        seen = {}
        doc = {**first, "_id": {"token": 1}}
        for change in ({"fragment": 2, "of": 2}, {"fragment": 1, "of": 3}, {"fragment": True, "of": 2},
                       {"fragment": Long(1), "of": 2}):
            with self.assertRaises(Violation):
                check(first, {**doc, "splitEvent": change}, seen)
            self.assertEqual(seen, {})
        check(first, doc, seen)
        with self.assertRaises(Violation):
            check(second, {**second, "_id": doc["_id"]}, seen)
        with self.assertRaises(Violation):
            check(second, {**second, "_id": {"token": 2}, "left": "x"}, seen)
        check(second, {**second, "_id": {"token": 2}}, seen)

    def test_resume_only_after_the_selected_fragment(self):
        plan = split.projected()
        first, second = readers(plan, "split.projected")
        resumes = [s.request["pipeline"] for s in plan.steps if "split.resume" in s.rules]
        self.assertEqual(len(resumes), 2)
        for row, pipeline in zip((first, second), resumes, strict=True):
            self.assertEqual(pipeline[0]["$changeStream"]["resumeAfter"].name, row["_id"].name)
            self.assertEqual(pipeline[1:], [split.projection(split.PROJECTED), split.STAGE])
        final, = readers(plan, "split.small")
        self.assertEqual(final["large"], "x" * 12)
        self.assertNotIn("splitEvent", final)
        with self.assertRaises(Unsupported):
            split.partition({"one": 20})

    def test_compact_text_is_byte_exact(self):
        text = RepeatedText("x", split.MIB)
        check(text, "x" * split.MIB, {})
        for invalid in ("x", "x" * (split.MIB - 1) + "y", b"x", ["x"]):
            with self.assertRaises(Violation):
                check(text, invalid, {})
        for char, count in (("ü", 1), ("xy", 10), ("x", 0), ("x", 1.2), ("x", 17 * split.MIB)):
            with self.assertRaises(Unsupported):
                RepeatedText(char, count)

    def test_driver_test_19_uses_exactly_one_input_document(self):
        _, example = sources.rows("split_events")
        plan, = [p for p in contract.compile_plans("split-events") if p.name.startswith("driver-")]
        create, insert, watch = plan.steps[:3]
        self.assertEqual(create.request["command"]["changeStreamPreAndPostImages"], {"enabled": True})
        self.assertEqual(watch.request["pipeline"], [split.STAGE])
        self.assertEqual(watch.request["opts"]["fullDocumentBeforeChange"], "required")
        update, = [call for call in plan.steps if call.command == "update"]
        self.assertEqual(update.request["filter"], {})
        values = [insert.request["document"]["value"], update.request["update"]["$set"]["value"]]
        self.assertEqual(values, [RepeatedText(c, example["size"]) for c in example["chars"]])
        calls = [call for call in plan.steps if "client.split" in call.rules]
        self.assertEqual([call.expect.fields["event"].fields["splitEvent"] for call in calls],
                         example["fragments"])
