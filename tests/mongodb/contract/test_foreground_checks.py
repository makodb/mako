"""Keep the special overload rule separate from both ordinary error readings."""

import unittest

from mongo80 import foreground_checks as model
from mongo80.terms import Long, Unsupported, Violation, check
import foreground_target as target


def kept():
    return {"opened": True, "before": True, "after": True, "during": True, "identified": True,
            "sameConnection": True, "healthyAfter": True, "faults": 1, "logins": 1}


class Foreground(unittest.TestCase):
    def test_separate_server_connection_ids(self):
        for v in (45, Long(48)):
            self.assertEqual(target.identified({"success": True, "reply": {"connectionId": v}}), int(v))
        for v in (True, -1, 0, 3.3, None):
            self.assertIsNone(target.identified({"success": True, "reply": {"connectionId": v}}))

    def test_overload_regardless_of_retry_label(self):
        for mode in ("overload", "retryable"):
            step, = model.history(mode).steps
            labels = step.request["enable"]["data"]["errorLabels"]
            self.assertIn(model.LABEL, labels)
            self.assertEqual("RetryableError" in labels, mode == "retryable")
            check(step.expect, kept(), {})
            for patch in ({"logins": 2}, {"faults": 0}, {"sameConnection": False}, {"after": False}):
                with self.assertRaises(Violation):
                    check(step.expect, dict(kept(), **patch), {})

    def test_ordinary_command_error(self):
        plan = model.history("command")
        step, = plan.steps
        for retained in (True, False):
            sample = kept() if retained else dict(kept(), logins=2, sameConnection=False)
            observed = [] if retained else [(plan.name, 0, None)]
            records = [{"history": plan.name, "sample": sample}]
            checks = [{"history": plan.name, "matched": retained}]
            target.summarize(records, [plan], observed, checks)
            with self.assertRaises(ValueError):
                target.summarize(records, [plan], observed, [])
        self.assertEqual(step.review.rule, model.RETAIN)

    def test_controlled_close_requires_fresh_login(self):
        step, = model.history("closed").steps
        check(step.expect, dict(kept(), logins=2, sameConnection=False), {})
        with self.assertRaises(Violation):
            check(step.expect, kept(), {})
        with self.assertRaises(Unsupported):
            model.history("other")
        for patch in ({"identified": False}, {"logins": True}, {"healthyAfter": False}, {"extra": 1}):
            with self.assertRaises(ValueError):
                target.validate(step, dict(kept(), **patch), False)
