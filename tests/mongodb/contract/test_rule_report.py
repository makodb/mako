from copy import deepcopy
import unittest

import rule_report as report


def gap(name, channel, count, step=None):
    profile = "driver-model/uri" if step is None else "replica"
    point = dict(suite="uri" if step is None else "all", history=name, profile=profile)
    if step is not None:
        point["step"] = step
    return dict(planned=2, passed=2 - count, profiles={profile: count}, channels={channel: count},
                firstUncredited={channel: point})


class RuleReports(unittest.TestCase):
    def setUp(self):
        self.registry = {k: {"layer": "client"} for k in ("a", "b", "other")}
        self.suites = [dict(suite="all", target="mongodb", steps=dict(total=3, passed=1),
                            failures=[dict(history="h", step=n, profile="replica", obligations=["a"])
                                      for n in (1, 2)],
                            publishedChecks=[dict(history="h", step=1, matched=False, rule="b"),
                                             dict(history="h", step=3, matched=True, rule="b")]),
                       dict(suite="uri", target="driver-model",
                            failures=[dict(history="check", rules=["other"])])]
        self.evidence = dict(registered=3, scheduled=3, unscheduled=[], allSites=0, withCredit=2,
                             layers={"client": dict(none=1, some=2)},
                             gaps=dict(a=gap("h", "steps", 2, 2), b=gap("h", "probes", 1, 1),
                                       other=gap("check", "programs", 1)),
                             profiles={"replica": dict(planned=4, passed=1),
                                       "driver-model/uri": dict(planned=2, passed=1)},
                             channels=dict(steps=dict(planned=2, passed=0), programs=dict(planned=2, passed=1),
                                           probes=dict(planned=2, passed=1)))

    def test_fully_reconciled_and_decision_links(self):
        sites = report.reconcile(self.evidence, self.registry, self.suites)
        self.assertEqual(sum(map(len, sites.values())), 4)
        self.assertIn(("steps", "all", "h", 2), sites["a"])
        self.assertIsNone(sites["b"]["probes", "all", "h", 1])
        self.assertEqual(report.review_links(sites, {"a": {}, "c": {"related": ["a", "other"]}}),
                         {"a": ("direct", ["a"]), "b": ("none", []), "other": ("related", ["c"])})

    def test_duplicate_position_or_rule_fails(self):
        group = self.suites[0]
        group["failures"][0]["obligations"].append("a")
        with self.assertRaisesRegex(ValueError, "rule list"):
            report.locations(self.suites)
        group["failures"][0]["obligations"].pop()
        group["failures"][0]["step"] = 2
        with self.assertRaisesRegex(ValueError, "repeated rule position"):
            report.locations(self.suites)

    def test_exact_sites_and_deficits(self):
        for key in ("history", "profile", "suite", "step"):
            data = deepcopy(self.evidence)
            data["gaps"]["a"]["firstUncredited"]["steps"][key] = "changed"
            with self.assertRaisesRegex(ValueError, "example position"):
                report.reconcile(data, self.registry, self.suites)
        for category in ("profiles", "channels"):
            data = deepcopy(self.evidence)
            next(iter(data[category].values()))["passed"] += 1
            with self.assertRaisesRegex(ValueError, "unbalanced"):
                report.reconcile(data, self.registry, self.suites)
        self.suites[0]["failures"][0]["profile"] = "standalone"
        with self.assertRaisesRegex(ValueError, "profile"):
            report.reconcile(self.evidence, self.registry, self.suites)

    def test_omission_cannot_be_treated_as_a_match(self):
        for attr in ("uncheckedPositions", "uncheckedComparisons"):
            suites = deepcopy(self.suites)
            suites[0][attr] = [{}]
            with self.assertRaisesRegex(ValueError, "complete"):
                report.reconcile(self.evidence, self.registry, suites)
        self.suites[0]["publishedChecks"][0]["matched"] = True
        with self.assertRaisesRegex(ValueError, "missing rule deficit"):
            report.reconcile(self.evidence, self.registry, self.suites)
