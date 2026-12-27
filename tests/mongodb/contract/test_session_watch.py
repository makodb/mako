from dataclasses import replace
import unittest

import contract
from mongo80 import session_methods as methods, session_watch as model
from mongo80.terms import Bind, DifferentFrom, Ref


class WatchSessionTests(unittest.TestCase):
    def test_session_on_continuation_and_cleanup(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 3)
        for plan in plans:
            starts = [i for i, step in enumerate(plan.steps) if model.PAIR in step.rules]
            self.assertEqual(len(starts), 2)
            for i, start in enumerate(starts):
                commands = [e["command"] for s in plan.steps[start:start + 7] for e in s.expect.fields["events"]]
                self.assertEqual([next(iter(c.fields)) for c in commands], ["aggregate", "getMore", "killCursors"])
                opening, get_more, close = [cmd.fields["lsid"]["id"] for cmd in commands]
                self.assertIsInstance(opening, Bind if i else Ref)
                if i:
                    self.assertIsInstance(opening.kind, DifferentFrom)
                self.assertEqual(get_more.name, opening.name)
                self.assertEqual(close, get_more)
                self.assertIn("sessionId", commands[0].absent)

    def test_errors_remain_available_after_next(self):
        for plan in model.histories():
            for slot in (1, 0):
                calls = [s for s in plan.steps if model.INVALID in s.rules and s.request.get("clientSlot", 0) == slot]
                opening, first, attempt, second, close = calls
                self.assertTrue(opening.expect.fields["success"])
                self.assertEqual(opening.request["opts"]["sessionId"], methods.OPTION)
                self.assertEqual(first, second)
                self.assertEqual(first.expect.fields["reply"], {})
                self.assertTrue(first.expect.fields["hasError"])
                self.assertFalse(attempt.expect.fields["success"])
                self.assertEqual(close.request["api"], "mongoc_change_stream_destroy")
                self.assertTrue(all(s.expect.fields["events"] == [] for s in calls))
            self.assertFalse(methods.approved(replace(plan, steps=plan.steps[:-1])))
