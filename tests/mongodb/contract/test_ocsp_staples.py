"""Signed certificate status and validity controls without a live TLS connection."""

from copy import deepcopy
import unittest

from mongo80 import ocsp_staples as model
from mongo80.terms import Unsupported
import run
import staple_target


class StapleTests(unittest.TestCase):
    def test_validity_is_half_open(self):
        for now, name in [(9, "future"), (10, "current"), (19, "current"), (20, "expired")]:
            self.assertEqual(model.validity(10, 20, now), name)
        for stop in (9, 10):
            with self.assertRaises(Unsupported):
                model.validity(10, stop, 15)

    def test_isolated_signed_fixtures_only(self):
        cases = model.histories()
        self.assertEqual(len(list(run.deployments(cases))), 4)
        plan = deepcopy(cases[0])
        plan.steps[0].request["ocspFixture"]["staple"] = "sibling"
        self.assertFalse(model.registered(plan))
        with self.assertRaises(ValueError):
            list(run.deployments([plan]))

    def test_rejection_requires_identity_or_time_mismatch_and_no_commands(self):
        for plan in model.histories():
            case = plan.steps[0].request["ocspFixture"]["staple"]
            accept = case == "current"
            verdict = [(plan.name, 1, None)]
            sample = {"sameCertificate": case != "sibling", "statusRequests": 0,
                      "window": "current" if case == "sibling" else case, "success": accept,
                      "acknowledged": accept, "selectionFailure": not accept, "statusError": not accept,
                      "greetings": int(accept), "pings": int(accept), "events": ["ping"] if accept else []}

            def replay(value):
                staple_target.summarize([{"history": plan.name, "sample": value}], [plan], verdict)

            replay(sample)
            for key in ("sameCertificate", "selectionFailure", "statusError", "success", "acknowledged"):
                with self.assertRaises(ValueError):
                    replay({**sample, key: not sample[key]})
            for change in ({"pings": 2}, {"statusRequests": 1}, {"greetings": not accept},
                           {"window": "expired" if sample["window"] == "current" else "current"}):
                with self.assertRaises(ValueError):
                    replay({**sample, **change})
            with self.assertRaises(ValueError):
                staple_target.summarize([], [plan], [])
