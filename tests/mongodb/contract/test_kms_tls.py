"""KMS TLS on two constructors, with no external requests."""

from dataclasses import replace
import unittest

import driver
from mongo80 import kms_tls as model, queryable
from mongo80.terms import Unsupported, Violation, check


class KMSTLS(unittest.TestCase):
    def test_primary_message_is_independent(self):
        for api in (model.AUTO, model.EXPLICIT):
            for provider in ("kmip", "kmip:named"):
                step, = model.program(api, provider, "disable").steps
                self.assertEqual(step.rules, (model.NEED,))
                self.assertEqual(step.review.rule, model.DIAGNOSTIC)
                for passed, failed in ((step.expect, step.review.expect), (step.review.expect, step.expect)):
                    check(passed, passed.fields, {})
                    with self.assertRaises(Violation):
                        check(failed, passed.fields, {})

    def test_both_constructors_and_allowed_options(self):
        plans = list(model.histories())
        self.assertEqual(len(set(p.name for p in plans)), 26)
        for p in plans:
            self.assertFalse(queryable.applies(p))
            step, = p.steps
            self.assertIsNone(step.command)
            self.assertFalse(step.expect.fields["events"])
            self.assertIn(step.request["api"], (model.AUTO, model.EXPLICIT))
        for key in (model.STATUS, model.STATUS.lower()):
            for value in (True, False):
                self.assertTrue(model.outcome({key: value})[1].fields["success"])

    def test_c_parser_by_name_and_documented_errors(self):
        for key in model.UNSAFE:
            self.assertEqual(model.outcome({key: True}), (model.SECURE, model.prohibited()))
            self.assertEqual(model.outcome({key: False}), (model.ALLOWLIST, model.prohibited()))
        for options in ({"tls": 1}, {model.STATUS: 0}, {"tls": True, model.STATUS: True}, {"unknown": True}):
            with self.assertRaises(Unsupported):
                model.outcome(options)

    def test_automatic_constructor_needs_exact_vault_registration(self):
        plan = model.program(model.AUTO, "kmip", "empty")
        self.assertIn("127.0.0.1:1/", driver.connection_string(1, plan, None))
        step, = plan.steps
        for delta in ({"options": {"new": True}}, {"provider": "other"}, {"queryable": True}):
            changed = replace(step, request={**step.request, **delta})
            with self.assertRaises(ValueError):
                driver.connection_string(1, replace(plan, steps=(changed,)), None)
