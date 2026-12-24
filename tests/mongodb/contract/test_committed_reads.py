from dataclasses import replace
import unittest

import contract
import voter_target
from mongo80 import committed_reads as txn, read_isolation as reads, voters
from mongo80.terms import Long, Timestamp, Unsupported, Violation, check


class MajorityCommitPoint(unittest.TestCase):
    def test_read_and_commit_use_the_same_session_and_increasing_transaction_numbers(self):
        with self.assertRaises(Unsupported):
            txn.history("local")
        for level in ("majority", "snapshot"):
            plan = txn.history(level)
            self.assertTrue(voter_target.chaining_selection([voters.bootstrap(), plan]))
            first, second = (s for s in plan.steps if "isolation.txn_read" in s.rules)
            early, late = (s for s in plan.steps if s.command == "commitTransaction")
            self.assertEqual(first.request["lsid"], second.request["lsid"])
            self.assertEqual(plan.steps.index(first) + 1, plan.steps.index(early))
            self.assertEqual(plan.steps.index(second) + 1, plan.steps.index(late))
            for n, (read, commit) in enumerate(((first, early), (second, late)), 1):
                self.assertEqual(read.request["readConcern"], {"level": level, "afterClusterTime": reads.LOCAL})
                self.assertTrue(read.request["startTransaction"])
                self.assertNotIn("readConcern", commit.request)
                self.assertNotIn("startTransaction", commit.request)
                for key in ("lsid", "autocommit", "txnNumber"):
                    self.assertEqual(read.request[key], commit.request[key])
                self.assertIs(type(read.request["txnNumber"]), Long)
                self.assertEqual(read.request["txnNumber"], n)
                self.assertFalse(commit.request["autocommit"])
                self.assertEqual(commit.request["writeConcern"], {"w": "majority"})
            self.assertEqual(early.request["maxTimeMS"], 1000)
            altered = replace(plan, steps=tuple(s for s in plan.steps if s is not second))
            with self.assertRaises(ValueError):
                voter_target.chaining_selection([voters.bootstrap(), altered])

    def test_bind_acknowledgment_time_and_reject_a_different_optime(self):
        step = next(s for s in txn.history("majority").steps if "isolation.txn_time" in s.rules)
        original = {reads.SEED.name: Timestamp(20)}
        reply = {"ok": 1, "n": 1, "operationTime": Timestamp(25), "opTime": {"ts": Timestamp(25)}}
        env = original.copy()
        check(step.expect, reply, env)
        self.assertEqual(env[reads.LOCAL.name], Timestamp(25))
        for t in (Timestamp(24), Timestamp(26), Long(25)):
            with self.assertRaises(Violation):
                check(step.expect, {**reply, "opTime": {"ts": t}}, original.copy())

    def test_expiration_on_commit_is_separate_from_earlier_success(self):
        for plan in txn.histories():
            cmd, again = (s for s in plan.steps if s.command == "commitTransaction")
            expires = {"ok": 0, "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "deadline"}
            check(cmd.expect, expires, {})
            check(again.expect, {"ok": 1}, {})
            detail = {k: v for k, v in expires.items() if k != "ok"}
            nested = {"ok": 1, "writeConcernError": detail}
            check(cmd.expect, nested, {})
            for wrong in ({"ok": 1}, {**expires, "code": 64}, {"ok": 1, "writeConcernError": {"code": 64}},
                          {**expires, "writeConcernError": detail}, {**nested, "code": 50},
                          {**nested, "writeErrors": []}, {"ok": 1, "writeErrors": [detail]},
                          {**nested, "ok": 0}, {**nested, "writeConcernError": {**detail, "code": 64}},
                          {**nested, "writeConcernError": {**detail, "codeName": "WriteConcernFailed"}},
                          {**nested, "writeConcernError": {**detail, "errmsg": ""}}):
                with self.assertRaises(Violation):
                    check(cmd.expect, wrong, {})
            with self.assertRaises(Violation):
                check(again.expect, expires, {})
            with self.assertRaises(Violation):
                check(again.expect, nested, {})
            for s, expected in zip((s for s in plan.steps if "isolation.txn_read" in s.rules),
                                   (reads.AFTER, reads.FINAL), strict=True):
                cursor = {"id": Long(0), "ns": reads.NS, "firstBatch": expected}
                check(s.expect, {"ok": 1, "cursor": cursor}, {})
                with self.assertRaises(Violation):
                    check(s.expect, {"ok": 1, "cursor": {**cursor, "firstBatch": reads.BEFORE}}, {})
