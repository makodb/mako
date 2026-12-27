"""Check both the command failure and the independent connection observation."""

import unittest

from mongo80 import reply_sections as model
from mongo80.terms import Unsupported, Violation, check
import reply_sections_target as target
import wire


class ReplySections(unittest.TestCase):
    def test_unknown_and_trailing_reply_section(self):
        ping = wire.frame(42, {"ping": 1, "$db": "admin"})
        response = wire.answer(ping, 1, {"ok": 1.0})
        self.assertEqual(target.first_response("ordinary", ping, response), response)
        for case in ("unknown", "trailing"):
            frame = target.first_response(case, ping, response)
            self.assertEqual(len(frame), int.from_bytes(frame[:4], "little"))
            self.assertEqual(frame[4:20], response[4:20])
            with self.assertRaises(Violation):
                wire.reply(frame, 42)
        for case in ("other", "unknown"):
            with self.assertRaises(Violation):
                target.first_response(case, ping, wire.answer(ping, 2, {"ok": 0.0}))

    def test_closure_before_retry(self):
        plan = model.history("unknown")
        sample = plan.steps[0].expect
        row = {"history": plan.name, "sample": sample}
        target.summarize([row], [plan], [(plan.name, 0, None)])
        for change in ({"sockets": [0, 0]}, {"closedBeforeReuse": False}, {"invalidReply": [False, False]}):
            with self.assertRaises(Violation):
                check(sample, dict(sample, **change), {})

    def test_reject_contradiction(self):
        step, = model.history("ordinary").steps
        for change in ({"success": [True]}, {"invalidReply": [True, False]}, {"replies": True},
                       {"events": [[], ["wrong"]]}, {"sockets": [0, True]}):
            with self.assertRaises(ValueError):
                target.validate(step, dict(step.expect, **change), False)
        with self.assertRaises(Unsupported):
            model.history("other")
