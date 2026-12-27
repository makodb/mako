"""The replay must retain retry limits, typed base overrides and partial IDs."""

from copy import deepcopy
from dataclasses import replace
import json
import unittest

from mongo80 import overload_options as model
from mongo80.terms import Unsupported, Violation, check
import overload_option_target as target


def response():
    return {"correct": True, "success": False, "error": 462, "faults": 3,
            "stored": [], "started": ["insert"] * 3, "failed": [462] * 3,
            "bases": ["int:50"] * 3, "durationUS": 300000, "gapsUS": [100000, 200000]}


class OverloadOptions(unittest.TestCase):
    def test_pinned_jitter_bounds(self):
        plan = model.backoff("half")
        step, = plan.steps
        for us in (295000, 599999):
            row = {"history": plan.name, "sample": dict(response(), durationUS=us, gapsUS=[95000, 200000])}
            target.summarize([row], [plan], [(plan.name, 0, None)])
        for update in ({"durationUS": 294999}, {"durationUS": 600000}, {"gapsUS": [200000, 100000]},
                       {"bases": ["Long:50"] * 3}, {"faults": 2}):
            with self.assertRaises(Violation):
                check(step.expect, dict(response(), **update), {})

    def test_typed_overrides(self):
        for key, text, base in (("double", "float:50.0", 100), ("string", "str:50", 100),
                                ("wide", "Long:50", 50), ("default", "missing", 100),
                                ("negative", "int:-2", 100), ("slower", "int:150", 150), ("zero", "int:0", 100)):
            step, = model.backoff(key).steps
            sample = dict(response(), bases=[text] * 3, gapsUS=[base * 2000, base * 4000], durationUS=base * 6000)
            check(step.expect, sample, {})
            target.validate(step, sample, False)

    def test_cursor_and_cleanup(self):
        for mode in model.PAGES:
            plan = model.page(mode)
            step, = plan.steps
            sample = json.loads(json.dumps(step.expect.fields, sort_keys=True))
            row = {"history": plan.name, "sample": sample}
            target.summarize([row], [plan], [(plan.name, 0, None)])
            for key in ("sameCursor", "sameSession", "correct"):
                with self.assertRaises(Violation):
                    check(step.expect, dict(sample, **{key: False}), {})
            if sample["success"]:
                self.assertEqual(sample["result"], {"ids": [1, 2], "count": 2})
                self.assertFalse(sample["cleanup"])
            else:
                self.assertEqual(sample["result"], {"ids": [1], "count": 2})
                with self.assertRaises(Violation):
                    check(step.expect, dict(sample, cleanup=[]), {})

    def test_only_page_retried(self):
        for key, attempts in (("plain", 1), ("once", 2), ("twice", 3), ("limit", 2),
                              ("off", 1), ("busy", 1), ("retry", 1), ("normal", 1)):
            step, = model.page(key).steps
            self.assertEqual(step.expect.fields["started"], ["bulkWrite"] + ["getMore"] * attempts)

    def test_corrupted_reports(self):
        step, = model.backoff("half").steps
        for update in ({"faults": True}, {"gapsUS": [100000]}, {"bases": [50] * 3}, {"durationUS": 299999}):
            with self.assertRaises(ValueError):
                target.validate(step, dict(response(), **update), False)
        step, = model.page("twice").steps
        sample = deepcopy(step.expect.fields)
        sample["result"]["count"] = True
        with self.assertRaises(ValueError):
            target.validate(step, sample, False)

    def test_unknown_fixture(self):
        plan = model.backoff("wide")
        step, = plan.steps
        altered = replace(step, request=dict(step.request, option=50))
        with self.assertRaises(ValueError):
            target.observe((17,), replace(plan, steps=(altered,)), None)
        with self.assertRaises(Unsupported):
            model.page("more")
        with self.assertRaises(Unsupported):
            model.backoff("larger")
