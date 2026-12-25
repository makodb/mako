import unittest

from mongo80 import timeout_streams as model
from mongo80.terms import Violation, check
import timeout_stream_target as target


class StreamDeadlineTests(unittest.TestCase):
    def test_blocking_next(self):
        for profile in model.PROFILES:
            plan = model.history(profile, "block")
            step, = plan.steps
            self.assertEqual(step.request["timeoutMS"], 20)
            self.assertEqual(step.request["install"]["mode"], "alwaysOn")
            self.assertEqual(step.request["install"]["data"]["blockTimeMS"], 15)
            sample = dict(step.expect, elapsedUS=20600)
            check(step.expect, sample, {})
            for change in ({"commands": ["aggregate", "getMore"]}, {"faults": 1},
                           {"nonzero": False}, {"timeout": False}):
                with self.assertRaises(Violation):
                    check(step.expect, {**sample, **change}, {})

    def test_timeout_resumes_the_existing_stream(self):
        plan = model.history(model.PROFILES[0], "resume")
        step, = plan.steps
        sample = dict(step.expect, elapsedUS=150005)
        passed = [(plan.name, 1, step)]
        rows = [{"history": plan.name, "sample": sample}]
        target.summarize(rows, [plan], passed)
        for change in ({"resumed": []}, {"alive": False}, {"code": None}, {"resumeFaults": 0}):
            with self.assertRaises(Violation):
                check(step.expect, {**sample, **change}, {})
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [])
        sample["code"] = False
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], passed)

    def test_limit_boundaries(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 8)
        for plan in plans:
            step, = plan.steps
            req = step.request
            if "maxAwaitTimeMS" in req:
                self.assertIn(req["maxAwaitTimeMS"], (20, 21))
                check(step.expect, {"invalid": True}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"invalid": False}, {})
            with self.assertRaises(ValueError):
                target.observe((27017,), {**req, "timeoutMS": 200})
