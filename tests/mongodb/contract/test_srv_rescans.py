"""Replay the changing roster independently from the SRV callback trace."""

from copy import deepcopy
import json
import unittest

from mongo80 import server_routers, srv_rescans as model
from mongo80.terms import Violation, check
import run
import srv_rescan_target as target


def sample():
    def rows(phase, number, when, count):
        return [{"phase": phase, "worker": phase != "initial", "ms": when, "lookup": number,
                 "host": model.TARGET} for _ in range(count)]

    raw = {"initial": model.INITIAL, "during": model.INITIAL, "final": model.EXPANDED,
           "pings": [True] * 3, "switchMS": 120020, "local": True,
           "samples": [*rows("initial", 1, 10, 2), *rows("during", 1, 60015, 3),
                       *rows("during", 2, 61030, 3), *rows("recovery", 3, 120970, 3)],
           "contacts": [{"host": model.TARGET, "port": 27019, "phase": "recovery", "kind": "success"}]}
    return {**raw, **target.summarize_trace(raw)}


class Polling(unittest.TestCase):
    def test_observe_one_change_across_distinct_clients(self):
        init = server_routers.bootstrap()
        plans = [init, *model.histories()]
        self.assertEqual(list(run.deployments(plans)), [(init.profile, plans)])
        self.assertTrue(all(p.steps[0].request["waitMS"] == 120000 for p in plans[1:]))
        with self.assertRaises(ValueError):
            list(run.deployments([*plans, plans[-1]]))

    def test_rejected_host_remains_absent_until_the_switch(self):
        plan = model.history("exception")
        step = plan.steps[0]
        observed = sample()
        self.assertEqual(observed["recoveryMS"], 950)
        target.summarize([{"history": plan.name, "sample": observed}], [plan], [(plan.name, 1, "ping")])
        for edit in ({"during": model.EXPANDED}, {"final": model.INITIAL}, {"recoveryMS": 2001},
                     {"pings": [True, False, True]}, {"connectedDuring": True}, {"newHeartbeat": False},
                     {"initialMS": 59000}, {"rescans": 0}, {"onWorker": False}):
            with self.assertRaises(Violation):
                check(step.expect, {**observed, **edit}, {})

    def test_validate_each_query_and_callback(self):
        step = model.history("string").steps[0]
        for field, value in (("worker", False), ("lookup", 3), ("phase", "initial"), ("host", "unused.test")):
            observed = sample()
            observed["samples"][3][field] = value
            with self.assertRaises(ValueError):
                target.validate(step, observed, False)
        observed = sample()
        del observed["samples"][3]
        incomplete = target.summarize_trace(observed)
        self.assertFalse(incomplete["complete"])
        with self.assertRaises(Violation):
            check(step.expect, {**observed, **incomplete}, {})

    def test_sorted_json_replay_preserves_field_types(self):
        step = model.history("deny").steps[0]
        value = json.loads(json.dumps(sample(), sort_keys=True))
        target.validate(step, value, False)
        for diff in ({"names": 1}, {"extra": False}, {"initialMS": 60015.0}):
            with self.assertRaises(ValueError):
                target.validate(step, {**value, **diff}, False)

    def test_inconsistent_replay_is_invalid(self):
        step = model.history("integer").steps[0]
        observed = sample()
        for key, value in (("switchMS", None), ("switchMS", 119999), ("contacts", []),
                           ("recoveryMS", 850), ("newHeartbeat", False)):
            with self.assertRaises(ValueError):
                target.validate(step, {**observed, key: value}, False)
        broken = deepcopy(observed)
        broken["contacts"][0]["phase"] = "during"
        with self.assertRaises(ValueError):
            target.validate(step, broken, False)

    def test_immediately_accepted_addition_is_distinct(self):
        step = model.history("allow").steps[0]
        value = sample()
        value.update(during=model.EXPANDED, switchMS=None)
        value["contacts"][0]["phase"] = "during"
        value["samples"] = value["samples"][:5]
        value.update(target.summarize_trace(value))
        target.validate(step, value, False)
        check(step.expect, value, {})
        with self.assertRaises(Violation):
            check(model.history("deny").steps[0].expect, value, {})
