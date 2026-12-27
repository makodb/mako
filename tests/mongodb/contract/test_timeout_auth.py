from dataclasses import replace
from types import SimpleNamespace
import unittest

from mongo80 import timeout_auth as model
import timeout_auth_target as target


class AuthenticatedTimeoutTests(unittest.TestCase):
    def test_connection_identity_and_order(self):
        req = {**model.background(False).steps[0].request, "waitMS": 0}
        log = target.Population()
        one = SimpleNamespace(connection_id=1)
        log.connection(model.CLOSED, one)
        log.connection(model.CREATED, one)
        log.connection(model.CLOSED, SimpleNamespace(connection_id=2))
        log.connection(model.READY, one)
        self.assertEqual(log.wait(req), [model.CREATED])
        log.connection(model.CLOSED, one)
        self.assertEqual(log.wait(req), [model.CREATED, model.CLOSED])

    def test_two_joined_deadlines(self):
        for short in (False, True):
            plan = model.selection(short)
            step, = plan.steps
            self.assertEqual(set(step.request["options"].values()), {10, 20})
            sample = {"enabled": True, "disabled": True, "elapsedUS": 15000, "timeout": True, "faults": 1}
            row = target.measurement(plan, sample)
            observed = [(plan.name, 1, step)]
            self.assertEqual(target.summarize([row], [plan], observed), [row])
            for change in ({"elapsedUS": 15001}, {"timeout": False}, {"faults": 0}):
                late = target.measurement(plan, {**sample, **change})
                self.assertEqual(target.summarize([late], [plan], []), [late])
                with self.assertRaises(ValueError):
                    target.summarize([late], [plan], observed)

    def test_only_redacted_outcomes_can_be_saved(self):
        plan = model.background(False)
        data = {"enabled": True, "disabled": True, "faults": 1, "events": [model.CREATED]}
        for change in ({"extra": "value"}, {"events": ["unreviewed"]}, {"enabled": 1}, {"faults": "1"}):
            with self.assertRaises(ValueError):
                target.measurement(plan, {**data, **change})
        with self.assertRaises(ValueError):
            target.observe(4, "path", replace(plan, name="unregistered"))
        with self.assertRaises(ValueError):
            target.observe(4, None, plan)
