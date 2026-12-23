import unittest

from mongo80 import child_sessions as child, sessions
from mongo80.terms import Long, Violation, check


class ChildSessions(unittest.TestCase):
    def test_parent_kill_loses_both_children_and_rejected_child_kill_preserves_them(self):
        for ext in child.CHILD, child.BOTH:
            killed = child.transaction("test", ext, "parent")
            rejected = child.transaction("test", ext, "child")
            for plan, selector in ((killed, child.PARENT), (rejected, {**child.PARENT, **ext})):
                self.assertEqual(plan.steps[3].request["killSessions"], [selector])
                self.assertEqual(plan.steps[4].request["lsid"], plan.steps[2].request["lsid"])
                self.assertEqual(plan.steps[4].request["txnNumber"], Long(0))
            for step in killed.steps[4], rejected.steps[3]:
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1}, {})
            self.assertEqual(killed.steps[5].expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(rejected.steps[5].expect.fields["cursor"].fields["firstBatch"], [child.DOC])

    def test_unrelated_or_read_only_token_does_not_authorize_completion(self):
        for action in ("commit", "abort"):
            plan = child.transaction("test", child.BOTH, action)
            token = plan.steps[3].request["recoveryToken"]
            self.assertEqual(token, {"recoveryShardId": "config"})
            for wrong in ({}, {"recoveryShardId": "other"}):
                with self.assertRaises(Violation):
                    check(plan.steps[2].expect, {"ok": 1, "n": 1, "recoveryToken": wrong}, {})

    def test_patterns_always_specify_one_parent_and_its_own_digest(self):
        for plan in child.controls():
            key, = plan.steps[1].request[plan.steps[1].command]
            if plan.steps[1].command == sessions.PATTERNS:
                key = key["lsid"]
            self.assertEqual((key["id"], key["uid"]), (child.SID, sessions.ANONYMOUS))
