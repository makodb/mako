"""Catalog cursor budgets need live ids, public commands and distinct replay evidence."""

from copy import deepcopy
import unittest

import catalog_deadline_target as target
from mongo80 import catalog_deadlines as model
from mongo80.terms import Violation, check


def sample(mode):
    if mode == "missing":
        return {"commands": [], "maxTimeMS": [], "result": "invalid", "kills": 0, "killFailures": 0,
                "count": 0, "killed": False, "valid": True}
    data = {"live": True, "pauseUS": 280000, "count": 1, "result": "ok", "valid": True,
            "commands": ["listIndexes"], "maxTimeMS": [199], "kills": 1, "killFailures": 0, "killed": True}
    if mode == "iteration":
        data.update(commands=["listIndexes", "getMore"], maxTimeMS=[None, None], count=2, kills=0, killed=False)
    if mode in ("default", "lifetime", "buffered"):
        data.update(result="timeout", count=2 if mode == "buffered" else 1)
    if mode == "override":
        data.update(closeUS=602000, faults=1)
    if mode == "bound":
        data.update(closeUS=201000, faults=1, killed=False, killFailures=1)
    return data


class CatalogDeadlineTests(unittest.TestCase):
    def test_each_mode_matches_and_requires_the_command_scope(self):
        for mode in model.MODES:
            observation = sample(mode)
            plan = model.history("listIndexes", mode)
            check(plan.steps[0].expect, observation, {})
            target.validate(plan.steps[0], observation, False)
            observation["commands"].append("getMore")
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, observation, {})

    def test_reject_premature_pause_buffer_loss_or_inherited_deadline_on_override(self):
        for mode, key, value in (("default", "pauseUS", 199999), ("buffered", "count", 1),
                                 ("lifetime", "live", False), ("iteration", "maxTimeMS", [200, None]),
                                 ("override", "closeUS", 201000), ("implicit", "killed", False),
                                 ("bound", "closeUS", 605000)):
            step = model.history("listIndexes", mode).steps[0]
            with self.assertRaises(Violation):
                check(step.expect, {**sample(mode), key: value}, {})

    def test_replay_requires_one_sample_and_correct_verdict_even_for_failures(self):
        plan = model.history("listIndexes", "bound")
        rows = [{"history": plan.name, "sample": sample("bound")}]
        observed = [(plan.name, 1, "listIndexes")]
        self.assertEqual(target.summarize(rows, [plan], observed), rows)
        for records in (rows * 2, [], [{"history": plan.name, "sample": {**sample("bound"), "faults": True}}]):
            with self.assertRaises(ValueError):
                target.summarize(records, [plan], observed)
        altered = deepcopy(rows)
        altered[0]["sample"]["closeUS"] = 640000
        with self.assertRaises(ValueError):
            target.summarize(altered, [plan], observed)
        self.assertEqual(target.summarize(altered, [plan], []), altered)
        with self.assertRaises(ValueError):
            target.summarize([], [plan], [])

    def test_target_rejects_an_unregistered_override_before_io(self):
        req = model.history("listCollections", "override").steps[0].request
        with self.assertRaises(ValueError):
            target.observe((1234,), dict(req, closeMS=0), object())
