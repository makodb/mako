from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import handshake_env as model
from mongo80.terms import Violation, check
import sources


class EnvironmentTests(unittest.TestCase):
    def test_published_inputs_and_isolation(self):
        plans = model.histories()
        rows = sources.rows("handshake_providers")
        self.assertEqual(len(rows), 9)
        self.assertEqual(len(plans), 14)
        for p, row in zip(plans[:9], rows, strict=True):
            env = driver.handshake_settings({"LD_LIBRARY_PATH": "lib", "AI_AGENT": "ambient",
                                             "AWS_REGION": "other", "OTHER": "value"}, p)
            self.assertEqual(env, {"LD_LIBRARY_PATH": "lib", **row["variables"]})
        changed = replace(plans[0], variables=(("OTHER", "custom"),))
        self.assertFalse(contract.registered_environment(changed))
        with self.assertRaises(ValueError):
            driver.handshake_settings({}, changed)
        with patch("client_frames.observe") as start, self.assertRaises(ValueError):
            driver.observe("program", 1, changed)
        start.assert_not_called()

    def test_case_selection_and_type_omission(self):
        self.assertEqual(model.faas({"AWS_EXECUTION_ENV": "EC2"}), {})
        self.assertEqual(model.faas({"VERCEL": "1", model.RUNTIME: "1", "AWS_REGION": "a",
                                     "VERCEL_REGION": "b"}), {"name": "vercel", "region": "b"})
        self.assertEqual(model.faas({"K_SERVICE": "s", "FUNCTIONS_WORKER_RUNTIME": "f"}), {})
        self.assertEqual(model.faas({model.RUNTIME: "1", model.MEMORY: "big"}), {"name": "aws.lambda"})
        self.assertEqual(model.faas({"FUNCTION_NAME": "f", "FUNCTION_MEMORY_MB": "2147483648"}),
                         {"name": "gcp.func"})
        self.assertNotIn("env", model.environment({}, False))
        self.assertEqual(model.environment({model.KUBE: "1"}, True)["env"]["container"],
                         {"runtime": "docker", "orchestrator": "kubernetes"})

    def test_docker_precondition_and_publish_both_google_rules(self):
        call = model.histories()[-1].steps[0]
        primary = call.expect.fields["initialHandshake"][0].fields["environment"]
        release = call.review.expect.fields["initialHandshake"][0].fields["environment"]
        original = model.environment({"FUNCTION_NAME": "f", "FUNCTION_REGION": "us-central1"}, False)
        check(primary, original, {})
        check(release, {"docker": False}, {})
        for pattern, actual in ((primary, {"docker": False}), (release, original),
                                (primary, {**original, "docker": True}), (release, {"docker": False, "env": {}})):
            with self.assertRaises(Violation):
                check(pattern, actual, {})

    def test_decoded_mismatch_retains_the_independent_predicate(self):
        import run
        plan = model.histories()[-1]
        step, = plan.steps
        actual = {"success": True, "reply": {"ok": 1.0, "isWritablePrimary": True},
                  "events": [{"name": "hello", "database": "admin", "command": {"hello": 1}}],
                  "initialHandshake": [{**model.GREETING.fields, "clientBytes": 140,
                                        "environment": {"docker": False},
                                        "client": {"driver": {"name": "mongoc", "version": "2.6.1"},
                                                   "os": {"type": "Linux"}}}]}
        report = {"sourceReviews": [], "failures": []}
        passed = set()
        with self.assertRaises(Violation) as failure:
            run.check_public_result(plan, 1, step, actual, {}, report, passed)
        with patch("builtins.print"):
            run.failed_call("mongodb", plan, 1, step, actual, report, failure.exception)
        self.assertFalse(passed)
        self.assertEqual(report["sourceReviews"], [{"history": plan.name, "step": 1,
                                                   "rule": step.review.rule, "matched": True}])
        self.assertTrue(report["failures"][0]["terminalReview"])
        with self.assertRaises(Violation):
            run.failed_call("mongodb", replace(plan, name="unregistered"), 1, step,
                            actual, report, failure.exception)

    def test_size_fallback_omits_optional_container_before_name(self):
        plan = model.histories()[5]
        self.assertEqual(len(dict(plan.variables)["AWS_REGION"]), 512)
        self.assertEqual(model.environment(dict(plan.variables), True), {"docker": True, "env": {"name": "aws.lambda"}})
