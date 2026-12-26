"""Initial host validation is observable independently of ping and selection."""

import copy
import unittest

from mongo80 import srv_validators as model
from mongo80.terms import Unsupported, Violation, check
import run
import srv_validator_target as target


def rejected(step):
    return {**step.expect.fields, "queries": 1}


class InitialValidator(unittest.TestCase):
    def test_default_suffix_and_callback_are_distinct(self):
        default = model.history("other_default").steps[0]
        suffix = model.history("suffix").steps[0]
        callback = model.history("external").steps[0]
        self.assertEqual(default.request["answers"], callback.request["answers"])
        self.assertFalse(default.expect.fields["accepted"])
        self.assertEqual(suffix.expect.fields["targets"], callback.expect.fields["targets"])
        self.assertEqual(callback.expect.fields["callbacks"], ["db.beta.test"])
        self.assertEqual(suffix.expect.fields["callbacks"], [])
        good = {**callback.expect.fields, "heartbeats": 2}
        check(callback.expect, good, {})
        for diff in ({"callbacks": []}, {"resolved": []}, {"heartbeats": 0}, {"pings": 0}, {"local": False}):
            with self.assertRaises(Violation):
                check(callback.expect, {**good, **diff}, {})

    def test_callback_input_and_seed_are_the_same_normal_form(self):
        for key in ("accept", "normalized", "short"):
            step = model.history(key).steps[0]
            fields = step.expect.fields
            self.assertEqual(fields["callbacks"], fields["targets"])
            self.assertEqual(fields["targets"], fields["resolved"])
            self.assertEqual(fields["targets"][0], step.request["answers"][0].lower().rstrip("."))

    def test_rejected_answers_do_not_reach_a_server(self):
        for key in ("reject", "mixed", "integer", "not_bool", "null", "plain", "other_default", "suffix_wrong"):
            step = model.history(key).steps[0]
            sample = rejected(step)
            check(step.expect, sample, {})
            for diff in ({"resolved": ["db.alpha.test"]}, {"heartbeats": 1}, {"pings": 1}, {"result": "connection"}):
                with self.assertRaises(Violation):
                    check(step.expect, {**sample, **diff}, {})

    def test_callback_error_is_retained(self):
        plan = model.history("wrap")
        sample = rejected(plan.steps[0])
        row = {"history": plan.name, "sample": sample}
        targets = [(plan.name, 1, "ping")]
        target.summarize([row], [plan], targets)
        for diff in ({"wrapped": False}, {"result": "raw"}, {"callbacks": []}, {"heartbeats": False}):
            with self.assertRaises(ValueError):
                target.summarize([{**row, "sample": {**sample, **diff}}], [plan], targets)

    def test_shared_endpoint_requires_registered_programs(self):
        plans = model.histories()
        self.assertEqual([group for _, group in run.deployments(plans)], [plans])
        changed = copy.deepcopy(plans[0])
        changed.steps[0].request["answers"] = []
        for cases in ([changed], [plans[0]] * 2):
            with self.assertRaises(ValueError):
                list(run.deployments(cases))
        with self.assertRaises(Unsupported):
            model.history("uri_option")
        with self.assertRaises(ValueError):
            target.observe((27017,), changed.steps[0].request)
