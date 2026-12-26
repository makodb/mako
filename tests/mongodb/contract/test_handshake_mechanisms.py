import unittest

import contract_export
from mongo80 import handshake_mechanisms as model
from mongo80.terms import Violation, check


class HandshakeMechanismTests(unittest.TestCase):
    def test_only_the_greeting_advertises_mechanisms(self):
        for case in model.RESPONSES:
            plan, replies = case.compile()
            body, = [step for step in plan.steps if step.command]
            self.assertEqual(body.request["command"], {"ping": 1})
            self.assertEqual(replies, ({"ok": 1.0},))
            hello = case.hello()
            self.assertEqual(hello[model.FIELD], list(case.advertised))
            self.assertEqual(plan.name, case.name)
            self.assertTrue(all(step.rules == (model.RULE,) for step in plan.steps))
            for bad in ({"success": False}, {"success": True, "events": [], "reply": {"ok": 1.0}}):
                with self.assertRaises(Violation):
                    check(body.expect, bad, {})

    def test_handshake_response_is_frozen(self):
        limits = [contract_export.term(case.hello()) for case in model.RESPONSES]
        self.assertEqual(len(limits), 6)
        for i, doc in enumerate(limits):
            self.assertNotIn(doc, limits[:i])
        self.assertEqual(model.CASES[0].advertised, ("unknownMechanism",))
