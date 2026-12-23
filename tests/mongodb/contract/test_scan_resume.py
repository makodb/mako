from dataclasses import replace
import unittest

import contract
from mongo80 import scan_resume as scan
from mongo80.terms import Binary, LaterTime, Long, Ref, Timestamp, Violation, check, resolve


def observed():
    return {"order": [{"_id": i, scan.RID: Long(k)} for i, k in enumerate((33, 22, 11, 44))]}


class ResumeScans(unittest.TestCase):
    def test_bind_only_checked_physical_positions_and_complete_token_documents(self):
        first = scan.resume("find").steps[3]
        env = observed()
        one = {"id": Long(91), "ns": first.request["$db"] + ".rows", "firstBatch": [{"_id": 2}]}
        token = {scan.RID: Long(11)}
        for bad in ({scan.RID: Long(33)}, {scan.RID: 11}, {**token, "unexpected": True},
                    {**token, scan.SYNC: Binary(b"short", 4)}, {"ts": Timestamp(1)}):
            with self.assertRaises(Violation):
                check(first.expect, {"ok": 1, "cursor": {**one, "postBatchResumeToken": bad}}, env)
        self.assertEqual(env, observed())
        full = {**token, scan.SYNC: scan.UUID}
        check(first.expect, {"ok": 1, "cursor": {**one, "postBatchResumeToken": full}}, env)
        again = scan.resume("find").steps[5]
        self.assertEqual(resolve(again.request, env)[scan.AFTER], full)

    def test_deletion_and_suffix_use_the_same_physical_order(self):
        for op in ("aggregate", "find"):
            delete, skip, exact = scan.deleted(op, 2).steps[-3:]
            self.assertEqual(resolve(delete.request, observed())["deletes"][0]["q"], {"_id": 0})
            rows = skip.expect.fields["cursor"].fields["firstBatch"]
            check(rows, [{"_id": 3}], observed())
            for bad in ([], [{"_id": 0}], [{"_id": 0}, {"_id": 3}]):
                with self.assertRaises(Violation):
                    check(rows, bad, observed())
            with self.assertRaises(Violation):
                check(exact.expect, {"ok": 0, "code": 2, "errmsg": "wrong failure"}, {})
        for env in ({}, {"order": [1, 2]}, {"order": []}):
            with self.assertRaises(Violation):
                resolve(scan.position(0), env)

    def test_only_the_saved_token_and_verified_order_survive_reopen(self):
        plan = scan.restart()
        last = plan.steps[-1]
        self.assertEqual(last.preserve, scan.PRESERVE)
        for altered in (replace(last, preserve=("first", *scan.PRESERVE)),
                        replace(last, request={**last.request, "limit": 1})):
            with self.assertRaisesRegex(ValueError, "invalid persistent identity"):
                contract.validate([replace(plan, steps=plan.steps[:-1] + (altered,))], contract.rulebook())

    def test_oplog_timestamps_advance_strictly(self):
        after = LaterTime(Ref("previous"))
        env = {"previous": Timestamp(17)}
        check(after, Timestamp(18), env)
        for bad in (Timestamp(16), Timestamp(17), Long(18)):
            with self.assertRaises(Violation):
                check(after, bad, env)
