"""Signed and unsigned temporal projections from the same twelve bytes."""

from dataclasses import replace
import unittest

from mongo80 import calendar_cases, date_form_cases, date_math_cases, objectid_seconds as model, stable_client
from mongo80.terms import Millis, ObjectId, Violation, check, same_pattern
import run


class ObjectIdSeconds(unittest.TestCase):
    def test_four_bytes_in_network_order(self):
        ids = (0x7fffffff, 0x80000000, 0xdeadbeef, 0xffffffff)
        signed = (2147483647, -2147483648, -559038737, -1)
        for n, time in zip(ids, signed, strict=True):
            for suffix in (bytes(8), model.RELEASE[4:]):
                value = ObjectId(n.to_bytes(4, "big") + suffix)
                self.assertEqual(model.as_date(value, signed=True), Millis(time * 1000))
                self.assertEqual(model.as_date(value, signed=False), Millis(n * 1000))
        for v in (ObjectId(bytes(11)), ObjectId(bytes(13)), model.RELEASE, None):
            with self.assertRaises(ValueError):
                model.as_date(v, signed=True)
        with self.assertRaises(ValueError):
            model.as_date(ObjectId(model.RELEASE), signed=1)

    def test_only_object_time_column_changes(self):
        for raw, c in zip(model.histories(), stable_client.ordinary(model.clients()), strict=True):
            step, call = raw.steps[1], c.steps[1]
            primary = step.expect.fields["cursor"].fields["firstBatch"]
            signed = step.review.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(raw.steps[0].request["documents"], model.rows())
            self.assertEqual(c.steps[0].request["documents"], model.rows())
            self.assertTrue(same_pattern(call.expect.fields["events"], call.review.expect.fields["events"]))
            self.assertEqual([e["name"] for e in call.expect.fields["events"]], ["aggregate", "getMore", "getMore"])
            self.assertEqual(primary, call.expect.fields["rows"])
            self.assertEqual(signed, call.review.expect.fields["rows"])
            for i, (original, alternative) in enumerate(zip(primary, signed, strict=True)):
                self.assertEqual(original["objectTime"], original["unsignedTime"])
                self.assertEqual(original["objectTime"], original["timestampTime"])
                self.assertEqual(alternative["objectTime"], original["signedTime"])
                self.assertEqual({**original, "objectTime": original["signedTime"]}, alternative)
                if i % 2:
                    for rows in (primary, signed):
                        self.assertEqual(rows[i - 1]["objectTime"], rows[i]["objectTime"])
            self.assertFalse(same_pattern(primary, signed))
            for p in (raw, c):
                self.assertTrue(run.independent_tail(p, 2))
                self.assertFalse(run.independent_tail(replace(p, steps=(*p.steps, p.steps[-1])), 2))

    def test_existing_projections_and_terminal_cursor_get_separate_verdicts(self):
        for module, expected in ((calendar_cases, 4), (date_form_cases, 2), (date_math_cases, 4)):
            plans = [h for h in module.histories() if any(model.WIRE == getattr(s.review, "rule", None)
                                                         for s in h.steps)]
            self.assertEqual(len(plans), expected)
            for plan in plans:
                self.assertTrue(run.independent_tail(plan, 2))
                step = plan.steps[1]
                self.assertIn("calendar.unsigned", step.rules)
                if plan.name.endswith("last_convert"):
                    document = {"_id": 1, **dict.fromkeys(("short", "named", "numeric"), Millis(-1000))}
                    check(step.review.expect.fields["cursor"].fields["firstBatch"], [document], {})
                    with self.assertRaises(Violation):
                        check(step.expect.fields["cursor"].fields["firstBatch"], [document], {})
        cursor, = [p for p in stable_client.ordinary(calendar_cases.clients()) if p.name == "driver-oid_epoch"]
        self.assertTrue(run.terminal_review(cursor, 2))
        self.assertEqual(cursor.steps[1].review.rule, model.DRIVER)
