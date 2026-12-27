from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import session_fork as model
from mongo80.terms import Binary, Violation, check


class ForkedSession(unittest.TestCase):
    def test_parent_and_child_identity(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 4)
        first = Binary(bytes.fromhex("23456789012345678123456789012345"), 4)
        second = Binary(bytes.fromhex("33456789012345678123456789012345"), 4)
        for plan in plans:
            called, = [s for s in plan.steps if "forkSession" in s.request]
            child = called.expect.fields["child"]
            self.assertEqual(child["commands"], 0)
            self.assertEqual(child["destroyedInherited"], called.request["forkSession"] == "checked")
            bindings = {}
            check(plan.steps[1].expect.fields["lsid"], {"id": first}, bindings)
            check(child["lsid"], {"id": second}, bindings)
            with self.assertRaises(Violation):
                check(child["lsid"], {"id": first}, bindings)
            getter = plan.steps[-2 if plan.name.endswith("_unused") else -3]
            check(getter.expect.fields["lsid"], {"id": first}, bindings)
            with self.assertRaises(Violation):
                check(getter.expect.fields["lsid"], {"id": second}, bindings)
            if plan.name.endswith("_unused"):
                self.assertEqual(getter.review.rule, model.PRUNE)
                self.assertTrue(run.independent_tail(plan, len(plan.steps) - 1))
            else:
                self.assertEqual([s.command for s in plan.steps if s.command], ["ping", "ping"])

    def test_child_reset_requires_one_canonical_client(self):
        plan = next(model.histories())
        for invalid in (replace(plan, profile="standalone"), replace(plan, steps=plan.steps[:-1]),
                        replace(plan, retry_reads=0)):
            with self.assertRaisesRegex(ValueError, "invalid forked session schedule"):
                driver.connection_string(27321, invalid, None)
            self.assertFalse(run.independent_tail(invalid, len(invalid.steps) - 1))
