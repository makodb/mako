from copy import deepcopy
import json
import unittest

import assertion_evidence
import exception_report as report


class Exceptions(unittest.TestCase):
    def setUp(self):
        self.a = dict(channel="step", suite="a", history="same", step=1, rules=["x"], positionRules=["x", "y"])
        self.b = dict(self.a, suite="b", comparison={"matched": False, "rule": "y"})
        rows = [self.a, self.b, {**self.a, "step": 2, "earlierFailure": 1}]
        self.index = {"counts": {"failedSteps": 4}, "comparisons": {"y": {}},
                      "topics": {"issue": rows, "other": [{"channel": "call"},
                                 {**self.b, "suite": "c", "comparison": {"matched": True, "rule": "y"}}]}}
        self.notes = {"issue": dict(kind="State", rules=["x", "y"], decision="Rule.", check="Check.")}

    def test_proxy_and_provider_are_distinct_observations(self):
        for key, title in (("client.socks_hello", "Proxy client configuration and hello"),
                           ("client.oidc_provider_both", "Built-in OIDC providers with in-memory responses")):
            self.assertEqual(report.refs.classify("helper", [key], {key: {}}), (title, [key]))

    def test_notes_well_formed(self):
        notes = json.loads(report.NOTES.read_bytes(), object_pairs_hook=assertion_evidence.unique)
        self.assertEqual({n["kind"] for n in notes.values()}, set(report.GROUPS))
        report.selected({"topics": {}, "counts": {"failedSteps": 0}}, notes)

    def test_preserves_input_and_separates_suites_and_later_differences(self):
        original = deepcopy(self.index)
        rows, counts, totals = report.selected(self.index, self.notes)
        self.assertEqual(rows, {"issue": [self.a, self.b]})
        self.assertEqual(counts["later", "single"], 1)
        self.assertEqual(counts["first", "second"], 1)
        self.assertEqual(totals, {("State", "single"): 1, ("State", "neither"): 1})
        self.assertEqual(self.index, original)

    def test_requires_review_and_known_clauses(self):
        with self.assertRaisesRegex(ValueError, "unreviewed"):
            report.selected(self.index, {})
        for change, message in (({"rules": ["x"]}, "new clause"), ({"kind": "Other"}, "invalid exception"),
                                ({"rules": ["x", "x"]}, "invalid exception"), ({"check": ""}, "invalid exception")):
            with self.assertRaisesRegex(ValueError, message):
                report.selected(self.index, {"issue": {**self.notes["issue"], **change}})

    def test_rejects_unbound_or_repeated_positions(self):
        for change, message in (({"positionRules": ["y"]}, "unbound"), ({"step": 0}, "unbound"),
                                ({"suite": "a"}, "duplicate first"),
                                ({"comparison": {"matched": False, "rule": "z"}}, "invalid second")):
            index = deepcopy(self.index)
            index["topics"]["issue"][1].update(change)
            with self.assertRaisesRegex(ValueError, message):
                report.selected(index, self.notes)
