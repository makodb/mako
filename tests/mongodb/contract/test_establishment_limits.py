"""Test CMAP verdicts and refusal of unregistered rate limit fixtures."""

from dataclasses import replace
import unittest

from mongo80 import establishment_limits as model
from mongo80.terms import Violation, check
import establishment_target as target


class EstablishmentLimit(unittest.TestCase):
    def setUp(self):
        self.plan = model.history(True)
        self.step, = self.plan.steps
        self.sample = {"configured": True, "disabled": True, "seeded": True, "endpoint": True,
                       "tls": True, "workers": 100, "found": 95, "started": 112, "checkedOut": 102,
                       "cleared": 0, "failures": ["connectionError"] * 10}

    def test_boundary_and_repeated_checkouts(self):
        for count in (10, 218):
            sample = dict(self.sample, started=count + 102, failures=["connectionError"] * count)
            row = {"history": self.plan.name, "sample": sample}
            target.summarize([row], [self.plan], [(self.plan.name, 0, None)])
        with self.assertRaises(ValueError):
            target.summarize([], [self.plan], [])

    def test_independent_conditions(self):
        for changes in ({"cleared": 1}, {"failures": ["connectionError"] * 9, "started": 111},
                        {"workers": 99}, {"seeded": False}, {"tls": False}, {"configured": False},
                        {"disabled": False}, {"endpoint": False}):
            sample = dict(self.sample, **changes)
            target.validate(self.step, sample, False)
            with self.assertRaises(Violation):
                check(self.step.expect, sample, {})

    def test_invalid_samples(self):
        for changes in ({"started": 111}, {"found": 101}, {"cleared": False},
                        {"failures": ["other"] * 10}, {"workers": -1}):
            with self.assertRaises(ValueError):
                target.validate(self.step, dict(self.sample, **changes), False)

    def test_unreviewed_parameters_and_trust(self):
        for req in (dict(self.step.request, workers=101), dict(self.step.request, query={}),
                    dict(self.step.request, configure=[])):
            plan = replace(self.plan, steps=(replace(self.step, request=req),))
            with self.assertRaises(ValueError):
                target.observe((23,), plan, "ca")
        for ports, trust in (((23,), None), ((1, 2), "ca"), ((True,), "ca")):
            with self.assertRaises(ValueError):
                target.observe(ports, self.plan, trust)
