import unittest

import driver
from mongo80 import handshake_env as model
from mongo80.client import ComparedCall
from mongo80.terms import Violation, check
import sources


class AgentTests(unittest.TestCase):
    def test_all_published_inputs_and_precedence(self):
        plans = model.agent_histories()
        rows = sources.rows("handshake_agents")
        self.assertEqual(len(rows), 14)
        self.assertEqual(len(plans), 30)
        for p, row in zip(plans[:14], rows, strict=True):
            env = driver.handshake_settings({"AI_AGENT": "ambient", "GEMINI_CLI": "1"}, p)
            self.assertEqual(env, row["variables"])
            self.assertEqual(model.agent(env), row["agent"])
        for n, (name, expected) in enumerate(model.KNOWN):
            env = dict.fromkeys((key for key, _ in model.KNOWN[n:]), "anything")
            self.assertEqual(model.agent({**env, model.GENERIC: "1"}), expected)
            self.assertEqual(dict(plans[14+n].variables), {name: "synthetic"})

    def test_generic_normalization_and_bytes(self):
        for raw, normalized in (("", None), ("   ", None), ("1", "ai_agent"), (" True ", "ai_agent"),
                                ("false", "false"), (" Ab_C-1 ", "ab_c-1"), ("A" * 63 + "é", "a" * 63),
                                ("A" * 62 + "É!", "a" * 62 + "é"), ("好" * 22, "好" * 21)):
            self.assertEqual(model.agent({"CURSOR_AGENT": "  ", model.GENERIC: raw}), normalized)

    def test_agent_alone_and_with_provider(self):
        plans = model.agent_histories()
        for p in plans:
            self.assertEqual(isinstance(p.steps[0], ComparedCall), bool(model.agent(dict(p.variables))))
        call = plans[13].steps[0]
        primary = call.expect.fields["initialHandshake"][0].fields["environment"]
        release = call.review.expect.fields["initialHandshake"][0].fields["environment"]
        cloud = {"name": "aws.lambda", "region": "us-east-2"}
        original = {"docker": False, "env": {**cloud, "agent": "claude_code"}}
        released = {"docker": False, "env": cloud}
        check(primary, original, {})
        check(release, released, {})
        for pattern, actual in ((primary, released), (release, original), (release, {"docker": False})):
            with self.assertRaises(Violation):
                check(pattern, actual, {})
