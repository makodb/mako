"""Require the complete handshake count and monitor-to-pool transitions."""

from copy import deepcopy
import unittest

import heartbeat_target
import monitor_scenario_target as target
from mongo80 import monitor_scenarios as model
from mongo80.terms import Violation, check


def report(plan, payload):
    observed = [(plan.name, 1, plan.steps[0])]
    record = heartbeat_target.measurement(plan, payload)
    return heartbeat_target.summarize([record], observed)


def sample(times):
    return {"install": {"ok": 1, "count": 8}, "off": {"ok": 1, "count": 8 + times},
            "ping": True, "entries": times}


class MonitorScenarios(unittest.TestCase):
    def test_unavailable_seeds_are_distinct_from_control(self):
        plan = model.unavailable()
        result = {"constructed": True, "selectionTimeout": True, "failedSeeds": 2, "control": True}
        self.assertTrue(report(plan, result))
        for key in result:
            with self.assertRaises(ValueError):
                report(plan, dict(result, **{key: 1 if key == "failedSeeds" else False}))

    def test_time_window_and_fault_count_both_apply(self):
        plan = model.program(False)
        for us in (2000000, 2513000, 3500000):
            payload = dict(sample(5), elapsedUS=us)
            check(plan.steps[0].expect, payload, {})
            self.assertTrue(report(plan, payload))
        for us in (1999999, 3500001, 2500000.0):
            with self.assertRaises(ValueError):
                report(plan, dict(sample(5), elapsedUS=us))
        for count in (4, 6):
            with self.assertRaises(ValueError):
                report(plan, dict(sample(count), elapsedUS=2500000))

    def test_callback_evidence_must_establish_each_checkpoint(self):
        plan = model.program(True)
        callbacks = ["succeeded", "ready", "succeeded", "failed", "cleared", "succeeded", "ready"]
        good = dict(sample(2), callbacks=callbacks, **model.order(callbacks))
        check(plan.steps[0].expect, good, {})
        self.assertTrue(report(plan, good))
        invalid = [callbacks[:i] + callbacks[i + 1:] for i in (0, 1, 3, 4, 5, 6)]
        invalid.extend([list(reversed(callbacks)), callbacks + ["unrecognized"]])
        for events in invalid:
            with self.assertRaises(ValueError):
                report(plan, dict(good, callbacks=events))
            with self.assertRaises(ValueError):
                report(plan, dict(good, callbacks=events, **model.order(events)))

    def test_observer_refuses_an_unreviewed_scope_before_contact(self):
        for plan in model.histories():
            self.assertTrue(model.registered(plan))
            changed = deepcopy(plan)
            changed.steps[0].request["options"]["appname"] = "outside"
            with self.assertRaises(ValueError):
                target.observe(27017, changed)
            with self.assertRaises(ValueError):
                target.observe(False, plan)
