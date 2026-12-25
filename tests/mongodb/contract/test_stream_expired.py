from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import stream_expired as expired
from mongo80.terms import Long, Ref, Violation, check


class InterruptedWatch(unittest.TestCase):
    def test_reopen_uses_the_last_cached_position_and_only_one_option(self):
        for i, plan in enumerate(expired.histories()):
            trigger = next(n for n, step in enumerate(plan.steps) if expired.KILL in step.rules)
            source = plan.steps[trigger - 1].expect.fields["token"]
            self.assertEqual(plan.steps[trigger].request["command"]["cursors"], [Ref("secondCursor")])
            action = plan.steps[trigger + 2]
            result = action.expect.fields
            first, cleanup, reopened, more = result["events"]
            self.assertEqual(first["command"].fields["getMore"], Ref("secondCursor"))
            self.assertEqual(cleanup.pattern["name"], "killCursors")
            self.assertEqual(more["name"], "getMore")
            key = "resumeAfter" if i else "startAfter"
            self.assertEqual(reopened["command"].fields["pipeline"],
                             [{"$changeStream": {key: source}}, {"$match": {"operationType": "insert"}}])
            env = {first["requestId"].name: Long(5)}
            failure = {"requestId": Long(5), "reply": {"ok": 0, "code": 43, "errmsg": "missing cursor"}}
            check(result["checkoutFailures"], [failure], env)
            for row in ({**failure, "requestId": Long(6)},
                        {**failure, "reply": {**failure["reply"], "code": 50}}):
                with self.assertRaises(Violation):
                    check(result["checkoutFailures"], [row], env)

    def test_the_explicit_kill_cannot_target_a_substituted_cursor(self):
        plan = next(expired.histories())
        step = plan.steps[12]
        command = {**step.request["command"], "cursors": [Long(1)]}
        altered = replace(step, request={**step.request, "command": command})
        other = replace(plan, steps=(*plan.steps[:12], altered, *plan.steps[13:]))
        with self.assertRaisesRegex(ValueError, "interrupted change stream"):
            driver.live_watch_constraint(None, 22051, other, {})
        with self.assertRaisesRegex(ValueError, "interrupted change stream"):
            contract.validate([other], contract.rulebook(), "client")
