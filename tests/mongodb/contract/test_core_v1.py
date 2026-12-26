from dataclasses import replace
import unittest

import core_v1 as v1
import run
from mongo80 import limit_cases


class CoreV1(unittest.TestCase):
    def test_selection_rebuilds_register_before_a_run(self):
        plans = run.selected("core-v1", None)
        index = v1.verify_index(plans)
        self.assertEqual(len(v1.COMMANDS), 32)
        self.assertEqual(set(index["inventory"]["commands"]["required"]), set(v1.COMMANDS))
        self.assertEqual(index["inventory"]["commands"]["optionalGridFS"], ["filemd5"])
        self.assertFalse(any("gridfs" in p.name.lower() for p in plans))
        self.assertTrue({"standalone", "replica", "secure", "auth-standalone",
                         "session-store", "test-replica"} <= index["schedule"].keys())
        self.assertTrue(all(index["requiredProfiles"].values()))
        self.assertIn("standalone-transaction-numbers", index["selection"])
        self.assertIn("driver-txn_lost_commit", index["selection"])
        for n in ("tuple_write", "tuple_build", "driver-tuple_write", "driver-tuple_build"):
            self.assertIn(n, index["selection"])

    def test_missing_duplicate_or_wrong_deployment_cannot_satisfy_a_behavior(self):
        plan = next(limit_cases.histories())
        item = {"histories": [plan.name], "rules": ["cursor.open"]}
        items = {"read": item}
        self.assertEqual(v1.resolve(items, [plan]), [plan])
        for plans in ([], [plan, plan], [replace(plan, profile="router")]):
            with self.assertRaises(ValueError):
                v1.resolve(items, plans)
        item["rules"] = [next(s.review.rule for s in plan.steps if s.review)]
        with self.assertRaisesRegex(ValueError, "no primary step"):
            v1.resolve(items, [plan])

    def test_a_comparison_cannot_make_up_for_a_missing_result(self):
        complete = dict(wholeSuite=True, inapplicable=[], failures=[], blocked=[], sourceReviews=[],
                        mandatoryReviews={}, passedSteps=2, steps=2, passedHistories=1, histories=1,
                        publishedChecks=[dict(rule="alternative", matched=True)], publishedExamples=[])
        v1.clean(complete, ["alternative"])
        for key, value in (("wholeSuite", False), ("inapplicable", ["skip"]), ("failures", [1]),
                           ("blocked", ["read"]), ("sourceReviews", [1]), ("mandatoryReviews", {"a": 1}),
                           ("passedSteps", 1), ("passedHistories", 0), ("publishedChecks", [])):
            with self.subTest(key=key), self.assertRaises(ValueError):
                v1.clean({**complete, key: value}, ["alternative"])

    def test_comparisons_require_their_controlling_rule_on_the_same_step(self):
        decisions = v1.read(v1.ROOT / "decisions.json")
        registry = {k: {"publishedAgainst": d["controls"]} for k, d in decisions.items()}
        step = {"compare": ["cursor.full_limit"], "require": ["cursor.limit_exhaust"]}
        index = {"comparisons": list(decisions), "selection": {"h": {"steps": [step]}}}
        v1.decisions(index, registry)
        with self.assertRaisesRegex(ValueError, "missing primary"):
            v1.decisions({**index, "selection": {"h": {"steps": [{**step, "require": []}]}}}, registry)
        with self.assertRaisesRegex(ValueError, "missing or stale"):
            v1.decisions({**index, "comparisons": []}, registry)
        with self.assertRaisesRegex(ValueError, "unanchored"):
            v1.decisions(index, {**registry, "cursor.full_limit": {"publishedAgainst": "wrong"}})
