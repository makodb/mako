"""Capped metadata, tailable position and independent cursor identities."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import driver
import ledger
import option_evidence
import run
from mongo80 import capped_option_pairs as cases, stable_client
from mongo80.terms import Bind, Long, Number, Ref, Violation, check


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class CappedOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = list(cases.histories(driver=False))
        cls.calls = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_all_options_and_only_constrained_type_pairs(self):
        _, manual = ledger.options(self.plans)
        scope = ("getMore", "killCursors", "cloneCollectionAsCapped", "convertToCapped")
        index = option_evidence.planned({name: manual[name] for name in scope}, self.plans)
        self.assertEqual((len(self.plans), len(self.calls)), (13, 13))
        self.assertEqual(index["totals"]["accepted"]["planned"], 13)
        self.assertEqual(index["totals"]["typePair"]["planned"], 9)
        for row in index["options"]:
            self.assertEqual("typePair" in row, row["path"] != "comment")
            expected = (row["command"], row["path"]) in {("killCursors", "cursors"), ("convertToCapped", "size")}
            self.assertEqual("valuePair" in row, expected)

    def test_bad_getmore_and_kill_both_leave_position_intact(self):
        for plan in self.plans[:5]:
            opening, bad, more, wait, insert, later, kill, closed, read = plan.steps[4:]
            handle = opening.expect.fields["cursor"].fields["id"]
            self.assertIs(type(handle), Bind)
            ref = Ref(handle.name)
            self.assertEqual([v["_id"] for v in batch(opening)], [4, 1])
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            for step, keys in ((more, [7]), (wait, []), (later, [2])):
                cursor = step.expect.fields["cursor"].fields
                self.assertEqual(step.request["getMore"], ref)
                self.assertEqual(cursor["id"], ref)
                self.assertEqual([v["_id"] for v in cursor["nextBatch"]], keys)
                self.assertEqual(step.request["maxTimeMS"], 40)
            self.assertEqual(kill.request["cursors"], [ref])
            self.assertEqual(kill.expect.fields["cursorsKilled"], [ref])
            self.assertEqual(closed.request["getMore"], ref)
            self.assertEqual(closed.expect.fields["code"], Number(43, True))
            self.assertEqual([v["_id"] for v in batch(read)], [1, 2, 4, 7])
            self.assertEqual(insert.command, "insert")

    def test_conversion_and_cloning_have_distinct_index_effects(self):
        for plan in self.plans[5:-1]:
            bad = plan.steps[4]
            copies = bad.command == "cloneCollectionAsCapped"
            metadata = [s.expect.fields for s in plan.steps if s.command == "collStats"]
            self.assertEqual([m["capped"] for m in metadata], [False, False, True] if copies else [False, True])
            indexes = [len(batch(s).members) for s in plan.steps if s.command == "listIndexes"]
            self.assertEqual(indexes, [2, 2, 1] if copies else [2, 1])
            rows = [[v["_id"] for v in batch(s)] for s in plan.steps if s.command == "find"]
            self.assertEqual(rows[0], [1, 2, 3])
            self.assertEqual(rows[-2 if copies else -1], [1, 2, 3, 5])
            if copies:
                self.assertEqual(rows[1], rows[-1])
                self.assertEqual(rows[1], [1, 2, 3, 4])
            if plan.name.endswith("_overflow"):
                self.assertGreater(bad.request["size"], 2**63)
                self.assertEqual(bad.expect.fields["code"], 2)
            if plan.name.endswith("_missing"):
                self.assertNotIn("size", bad.request)
                self.assertEqual(bad.expect.fields["code"], 72)

    def test_only_the_two_published_conversion_failures(self):
        step = self.plans[-1].steps[8]
        for code in (166, 20):
            check(step.expect, {"ok": 0, "code": code, "errmsg": "rejected"}, {})
        for code in (Long(166), 26, 72, 0):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": code, "errmsg": "rejected"}, {})

    def test_c_driver_waits_for_the_real_id_before_encoding_getmore_and_kill(self):
        handle = Long(2**40 + 7)
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            for plan in self.calls[:5]:
                bindings = {}
                send = driver.live_cursor_command(None, 22051, plan, bindings)
                self.assertEqual(bsoncodec.decode(send(4)), plan.steps[4].request)
                self.assertRaises(Violation, send, 6)
                self.assertRaises(Violation, send, 10)
                expected = plan.steps[4].expect.fields["reply"]
                batch = expected.fields["cursor"].fields
                check(expected, {"ok": 1, "cursor": {**batch, "id": handle}}, bindings)
                for i in (6, 7, 9, 11):
                    value = bsoncodec.decode(send(i))["command"]["getMore"]
                    self.assertIs(type(value), Long)
                    self.assertEqual(value, handle)
                self.assertEqual(bsoncodec.decode(send(10))["command"]["cursors"], [handle])
                for changed in (replace(plan, profile="replica"), replace(plan, steps=plan.steps[:-1]), self.calls[5]):
                    self.assertRaisesRegex(ValueError, "registered cursor command",
                                           driver.live_cursor_command, None, 22051, changed, {})

    def test_cannot_resume_after_a_failed_cursor_open(self):
        for plan in (self.plans[0], self.calls[0]):
            self.assertFalse(run.independent_tail(plan, 5))
            self.assertTrue(run.independent_tail(plan, 6))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 6))
