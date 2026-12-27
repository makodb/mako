"""The two load-balanced services must validate the same client-facing name."""

from dataclasses import replace
import unittest

from mongo80 import service_certificates as model
from mongo80.terms import Unsupported, Violation, check
import service_cert_target as target


class ServiceNames(unittest.TestCase):
    def test_stable_distinct_services(self):
        for key in ("dns", "address"):
            plan = model.history(key)
            sample = {"verification": ["valid"] * 4, "greetings": 4,
                      "services": [0, 1, 0, 1], "native": [True, True]}
            row = {"history": plan.name, "sample": sample}
            target.summarize([row], [plan], [(plan.name, 0, None)])
            for patch in ({"services": [0] * 4}, {"native": [True, False]}, {"services": [0, 1, 1, 0]}):
                with self.assertRaises(Violation):
                    check(plan.steps[0].expect, dict(sample, **patch), {})

    def test_wrong_identity_is_not_a_trust_failure(self):
        plan = model.history("mismatch")
        sample = {"verification": ["mismatch", "mismatch"], "greetings": 0, "services": [], "native": []}
        step, = plan.steps
        check(step.expect, sample, {})
        with self.assertRaises(Violation):
            check(step.expect, dict(sample, verification=["untrusted", "mismatch"]), {})
        for patch in ({"native": [True]}, {"greetings": 1}, {"verification": ["mismatch"]}):
            with self.assertRaises(ValueError):
                target.validate(step, dict(sample, **patch), False)
        with self.assertRaises(ValueError):
            target.native(2, None, plan, None)

    def test_declared_loopback_profiles_only(self):
        plan = model.history("dns")
        step, = plan.steps
        unregistered = replace(plan, steps=(replace(step, request=dict(step.request, host="other")),))
        with self.assertRaises(ValueError):
            target.observe(None, unregistered, None)
        with self.assertRaises(Unsupported):
            model.history("invalid")
