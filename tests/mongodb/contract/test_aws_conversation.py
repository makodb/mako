"""Source choice, AWS message boundaries and report redaction."""

from dataclasses import replace
import unittest

import aws_target as target
from mongo80 import aws_conversation as model
from mongo80.terms import Unsupported, Violation, check


class Conversation(unittest.TestCase):
    def test_host_scopes_and_lengths(self):
        self.assertEqual(model.region("localhost"), "us-east-1")
        self.assertEqual(model.region("sts.amazonaws.com"), "us-east-1")
        self.assertEqual(model.region("example.test"), "test")
        name = model.HOSTS["last-legal"]
        self.assertEqual(len(name), 255)
        self.assertEqual(model.region(name), "eu-west-1")
        for wrong in ("", name + "b", ".us", "a..b", "sts.test.", None):
            with self.assertRaises(Unsupported):
                model.region(wrong)

    def test_nonce_boundary(self):
        for size in (0, 32, 63, 64, 65):
            for prefix in (False, True):
                self.assertEqual(model.valid_nonce(size, prefix), size == 64 and prefix)
        for case in model.SIZES:
            self.assertEqual(model.exchange(case).fields["wire"], ["hello", "saslStart"])

    def test_environment_is_independent_of_user_or_instance(self):
        initial = {"AWS_PROFILE": "unavailable", "AWS_WEB_IDENTITY_TOKEN_FILE": "unused",
                   "AWS_SECRET_ACCESS_KEY": "unused", "AWS_SESSION_TOKEN": "unused",
                   "MONGODB_URI": "unused", "HOME": "unused"}
        for case in model.CASES:
            env = target.environment(initial, case)
            self.assertEqual(env["AWS_EC2_METADATA_DISABLED"], "true")
            self.assertNotIn("unused", env.values())
            self.assertNotIn("AWS_PROFILE", env)
            self.assertNotIn("AWS_WEB_IDENTITY_TOKEN_FILE", env)
            self.assertEqual("AWS_SESSION_TOKEN" in env, case in ("temporary", "session-only"))
            self.assertTrue("AWS_ACCESS_KEY_ID" in env or "AWS_SESSION_TOKEN" in env)
        self.assertEqual(initial["HOME"], "unused")
        self.assertFalse(target.hidden(target.DUMMY.encode()))
        self.assertFalse(target.hidden(target.URI_DUMMY.encode()))

    def test_replay_requires_an_independent_result(self):
        plan = model.program("uri")
        step, = plan.steps
        expected = step.review.expect.fields
        check(step.review.expect, expected, {})
        with self.assertRaises(Violation):
            check(step.expect, expected, {})
        one = [{"history": plan.name, "sample": expected}]
        labels = [{"history": plan.name, "matched": True}]
        self.assertEqual(target.summarize(one, [plan], [], labels), one)
        for malformed in ({"region": "unknown"}, {"raw": ""}, {"first": 1}, {"wire": []}, {"source": "none"}):
            with self.assertRaises(ValueError):
                target.validate(step, {**expected, **malformed}, True)
        with self.assertRaises(ValueError):
            target.summarize(one, [plan], [], [])
        with self.assertRaises(ValueError):
            target.summarize(one, [plan], [(plan.name, 1, step)], labels)

    def test_peer_requires_identical_registered_call(self):
        plan = model.program("ordinary")
        step, = plan.steps
        with self.assertRaises(ValueError):
            target.observe(1, replace(plan, steps=(replace(step, request={**step.request, "endpoint": "other"}),)), None)
