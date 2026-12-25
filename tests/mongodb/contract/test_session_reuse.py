from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import session_reuse as model
from mongo80.terms import Binary, Violation, check


class SessionPoolOrder(unittest.TestCase):
    def test_four_schedules_are_canonical(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans(model.SUITE))
        for i, p in enumerate(plans):
            self.assertEqual(sum(s.command == "ping" for s in p.steps), 2 if i < 2 else 0)
            self.assertEqual(sum(s.command is None and s.request.get("poolOrder", False) for s in p.steps), 12)
            self.assertEqual(sum(run.independent_tail(p, n) for n in range(1, len(p.steps))), 0 if i < 2 else 2)
            driver.connection_string(26719, p, None)
            changed = list(p.steps)
            n = next(i for i, s in enumerate(changed) if s.request.get("alternateSession"))
            s = changed[n]
            changed[n] = replace(s, request={**s.request, "alternateSession": False})
            candidate = replace(p, steps=tuple(changed))
            with self.assertRaisesRegex(ValueError, "session pool order"):
                driver.connection_string(26719, candidate, None)
            self.assertFalse(any(run.independent_tail(candidate, n) for n in range(1, len(candidate.steps))))

    def test_unused_and_fresh_identifiers_have_distinct_expectations(self):
        ids = [Binary(bytes.fromhex(f"0000000000004000800000000000000{n}"), 4) for n in range(4)]
        for pooled in (False, True):
            steps = [s for s in model.history(False, pooled).steps if s.request["api"].endswith("get_lsid")]
            env = {}
            for i, (step, index) in enumerate(zip(steps, [0, 1, 1, 0], strict=True)):
                matches = {name: index == j for j, name in enumerate("ABCD"[:i])}
                value = {"success": True, "events": [], "lsid": {"id": ids[index]}, "matches": matches}
                check(step.expect, value, env)
                if i < 2:
                    continue
                fresh = {**value, "lsid": {"id": ids[i]}, "matches": dict.fromkeys(matches, False)}
                check(step.review.expect, fresh, {})
                for pattern, invalid in ((step.review.expect, value), (step.expect, fresh),
                                         (step.expect, {**value, "lsid": {"id": ids[1-index]}})):
                    with self.assertRaises(Violation):
                        check(pattern, invalid, dict(env))
