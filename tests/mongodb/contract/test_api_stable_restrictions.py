from dataclasses import replace
import unittest

from mongo80 import api_stable_restrictions as m
from mongo80.terms import Number, OneOf, Violation, check
import run
import stable_fields


class StableRestrictions(unittest.TestCase):
    def test_timestamp_and_visibility(self):
        for key, stamp in m.STAMPS.items():
            h = m.timestamp(key)
            self.assertFalse(any(s.command == "prepareTransaction" for s in h.steps))
            self.assertTrue(all(s.request["apiStrict"] is True for s in h.steps[1:]))
            before, inside, commit = h.steps[3:6]
            for step, rows in ((before, []), (inside, [m.child.DOC]),
                               (h.steps[-2], [] if stamp is not None else [m.child.DOC])):
                self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], rows)
            self.assertTrue(run.independent_tail(h, 6))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 6))
            if stamp is None:
                self.assertNotIn("commitTimestamp", commit.request)
                self.assertEqual(commit.expect.fields["ok"], Number(1))
                self.assertIsNotNone(stable_fields.admitted(commit))
            else:
                self.assertIsNone(stable_fields.admitted(commit))
                self.assertEqual(commit.expect.fields["code"], 14 if key == "number" else 72)
                cleanup = h.steps[6]
                self.assertIsInstance(cleanup.expect, OneOf)
                check(cleanup.expect, {"ok": 1.}, {})
                check(cleanup.expect, {"ok": 0., "errmsg": "gone", "code": 251}, {})
                with self.assertRaises(Violation):
                    check(cleanup.expect, {"ok": 0., "errmsg": "other", "code": 72}, {})

    def test_temporary_control_in_two_modes(self):
        for driver in (False, True):
            for flag in (False, True):
                h = m.temporary(flag, driver=driver)
                before, trial, after, normal, catalog = h.steps[-5:]
                self.assertEqual(before, after)
                self.assertIsNone(stable_fields.admitted(trial))
                trial_cmd = trial.request["command"] if driver else trial.request
                normal_cmd = normal.request["command"] if driver else normal.request
                self.assertEqual({**normal_cmd, "temp": flag}, trial_cmd)
                result = catalog.expect.fields["reply"] if driver else catalog.expect
                entry, = result.fields["cursor"].fields["firstBatch"]
                self.assertEqual(entry.fields["options"], {})
                self.assertEqual(entry.fields["idIndex"].fields["name"], "_id_")
