from dataclasses import replace
import unittest

from mongo80 import api_stable_indexes as m
from mongo80.terms import Violation, check
import run


class StableIndexes(unittest.TestCase):
    def test_commit_quorum_matches_build_and_preference(self):
        for value in m.QUORUM:
            h = m.history("quorum_" + str(value), driver=True)
            self.assertEqual(h.profile, "replica")
            cmd = h.steps[3]
            self.assertNotIn("$readPreference", cmd.request["command"])
            self.assertEqual(cmd.request["command"]["commitQuorum"], value)
            started = cmd.expect.fields["events"][0]["command"].fields
            self.assertEqual(started["$readPreference"], {"mode": "primaryPreferred"})
            self.assertTrue(started["apiStrict"])
            reply = cmd.expect.fields["reply"]
            minimal = {"ok": 1., "numIndexesBefore": 1, "numIndexesAfter": 3}
            check(reply, minimal, {})
            check(reply, {**minimal, "commitQuorum": value}, {})
            with self.assertRaises(Violation):
                check(reply, {**minimal, "commitQuorum": "other"}, {})

    def test_absent_before_conversion_and_on_a_repeated_hide(self):
        for label in ("by_name", "by_key"):
            h = m.history(label, driver=False)
            hide, repeat, show, convert, adjust = [s for s in h.steps if s.command == "collMod"]
            self.assertNotEqual(hide.request["index"], repeat.request["index"])
            check(repeat.expect, {"ok": 1.}, {})
            with self.assertRaises(Violation):
                check(repeat.expect, {"ok": 1., "hidden_old": True}, {})
            self.assertFalse(show.expect.fields["hidden_new"])
            with self.assertRaises(Violation):
                check(convert.expect, {"ok": 1., "expireAfterSeconds_new": 60, "expireAfterSeconds_old": 0}, {})
            check(adjust.expect, {"ok": 1., "expireAfterSeconds_new": 120, "expireAfterSeconds_old": 60}, {})
            self.assertTrue(run.independent_tail(h, 5))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 5))

    def test_drop_does_not_drop_the_identity_index(self):
        for label in m.SELECTORS:
            h = m.history(label, driver=False)
            drop, listing, read = h.steps[-3:]
            self.assertEqual(drop.request["index"], m.SELECTORS[label])
            items = listing.expect.fields["cursor"].fields["firstBatch"].members
            self.assertEqual(len(items), 2 if label in ("key", "name") else 1)
            self.assertEqual(items[0].fields["name"], "_id_")
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [m.ROW])
