"""A retry must associate the returned error with its originating router."""

import unittest

from mongo80 import retry_origin as model
from mongo80.terms import Unsupported, Violation, check
import retry_origin_target as target


class RetryOrigin(unittest.TestCase):
    def test_which_reply_describes_an_attempt(self):
        for suffix, first, second, origin in (("second", False, False, 1), ("first_empty", True, False, 1),
                                              ("second_empty", False, True, 0), ("both_empty", True, True, 0)):
            step = model.history("write_" + suffix).steps[0]
            data = [point["data"] for point in step.request["points"]]
            self.assertEqual([model.NO in d["errorLabels"] for d in data], [first, second])
            self.assertEqual([model.RETRY in d["errorLabels"] for d in data], [True, False])
            self.assertEqual([d["errorCode"] for d in data], [91, 2])
            self.assertEqual(step.expect.fields["origin"], origin)
            self.assertEqual(step.expect.fields["code"], data[origin]["errorCode"])
            self.assertEqual(step.expect.fields["started"], [0, 1])

    def test_previous_error_and_no_dispatch_on_reselection_failure(self):
        for action in ("read", "write"):
            for reason in ("disabled", "unavailable"):
                plan = model.history(action + "_" + reason)
                step = plan.steps[0]
                sample = {"started": [0], "failed": [0], "codes": [91], "faults": [1, 0], "code": 91,
                          "origin": 0, "result": "server", "refused": reason == "unavailable"}
                row = {"history": plan.name, "sample": sample}
                observed = [(plan.name, 1, step.command)]
                target.summarize([row], [plan], observed)
                for diff in ({"origin": 1}, {"code": 2}, {"result": "driver", "origin": None},
                             {"refused": reason != "unavailable"}, {"started": [0, 1]}, {"faults": [1, 1]}):
                    with self.assertRaises(ValueError):
                        target.summarize([{**row, "sample": {**sample, **diff}}], [plan], observed)

    def test_disagreeing_addresses_cannot_pass(self):
        for mode in ("read_second", "write_second", "write_second_empty"):
            step = model.history(mode).steps[0]
            sample = step.expect.fields
            for diff in ({"origin": 1 - sample["origin"]}, {"started": [1, 0]}, {"failed": [0, 0]},
                         {"codes": [2, 91]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**sample, **diff}, {})
        with self.assertRaises(Unsupported):
            model.history("unregistered")
        with self.assertRaises(ValueError):
            target.observe((1, 1), model.history("read_second").steps[0].request, None)
