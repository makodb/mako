import json
from copy import deepcopy
from unittest import TestCase
from unittest.mock import patch

import assertion_difference as difference
import assertion_evidence as evidence
import auth_monitor_target
import reference_report
import run
import sources
from mongo80 import auth_monitor as auth, lb_programs as lb
from mongo80.terms import Violation


class PublishedEvidence(TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inventory = evidence.prepare(*(sources.rows(n) for n in ("unified", "assertions", "conditional")))

    def setUp(self):
        self.plan = auth.program(auth.CHECKOUT)
        self.step, = self.plan.steps
        self.key = self.plan.suite + ".json", self.plan.index
        self.inputs = {self.key: self.inventory[0][self.key]}, {self.plan.name}
        self.suite = {"target": "mongodb", "suite": auth.SUITE, "programs": 1, "failures": []}
        self.report = {"suites": [self.suite]}
        self.links = evidence.selected({("mongodb", auth.SUITE): [self.plan]}, self.inputs[1])

    def isolated(self):
        started, clear, closed = self.step.expect["events"]
        wrong = {**self.step.expect, "faults": 1, "events": [started, closed, clear]}
        with self.assertRaises(auth_monitor_target.ClosedBeforeClear) as caught:
            auth_monitor_target.verify(self.plan, wrong)
        with patch("builtins.print"):
            run.record_failure("mongodb", self.suite["failures"], self.plan, 1, self.step, caught.exception)
        payload = {**self.suite, "steps": 1, "histories": 1, "inapplicable": [], "blocked": [],
                   "additionalReplicaBootstraps": 0, "deploymentHistories": {self.plan.profile: 1},
                   "passedHistories": 0, "passedSteps": 0, "passingWitnesses": {}, "publishedExamples": [],
                   "sourceReviews": [], "offlineChecks": {"tests": 1}}
        summary = reference_report.server_summary([self.plan], payload, {})
        self.assertEqual(summary["passed"], 0)
        self.assertEqual(summary["steps"]["failed"], 1)
        self.suite.update(summary)
        return summary["failures"][0]

    def test_an_isolated_difference_accounts_for_positions_and_the_group(self):
        failure = self.isolated()
        self.assertEqual(failure["assertionMismatch"],
                         {"eventOrder": ["connectionCheckOutStartedEvent", "connectionClosedEvent", "poolClearedEvent"]})
        group = "/tests/0/expectEvents/0"
        self.assertEqual(failure["failedAssertionPaths"], [group, group + "/events/1", group + "/events/2"])
        stored = json.loads(json.dumps(self.report, sort_keys=True), object_pairs_hook=evidence.unique)
        audit = evidence.collect(*self.inputs, stored, self.links)
        self.assertEqual(audit["siteCounts"], {"matched": 6, "different": 3})
        self.assertEqual(audit["casesByModeledSites"], {"different": 1})
        view = evidence.collect(*self.inputs, stored, self.links, lookup=self.key)
        self.assertEqual([s["path"] for s in view["sites"] if s["verdict"] == "different"],
                         failure["failedAssertionPaths"])
        failure["failedAssertionPaths"].append("/tests/0/nonexistent")
        with self.assertRaisesRegex(ValueError, "unaccounted"):
            evidence.collect(*self.inputs, self.report, self.links)

    def test_multiple_differences_or_startup_errors_leave_sites_unconfirmed(self):
        failure = self.isolated()
        self.suite["failures"].append(deepcopy(failure))
        for state in ({"failures": self.suite["failures"]}, {"failures": [{"history": self.plan.name}]},
                      {"blocked": [self.plan.name], "failures": []}):
            report = {"suites": [{**self.suite, **state}]}
            audit = evidence.collect(*self.inputs, report, self.links)
            self.assertEqual(audit["siteCounts"], {"unconfirmed": 9})
        for invalid in ([], self.links * 2, [dict(self.links[0], histories=["missing"])],
                        [dict(self.links[0], target="other")]):
            with self.assertRaises(ValueError):
                evidence.collect(*self.inputs, self.report, invalid)

    def test_checkout_count_is_the_operation_before_close(self):
        for i, pos in [(3, 6), (5, 5)]:
            plan = lb.program(lb.CURSOR, i)
            expected = f"/tests/{i}/operations/{pos}"
            self.assertEqual(difference.failed_paths(plan, {"beforeClose": 0}), [expected])
            for bad in ({"beforeClose": 1}, {"beforeClose": False}, {"beforeClose": 0, "other": 1}):
                with self.assertRaisesRegex(ValueError, "pre-close"):
                    difference.failed_paths(plan, bad)
        with self.assertRaisesRegex(ValueError, "unreviewed"):
            difference.failed_paths(lb.program(lb.CURSOR, 2), {"beforeClose": 0})

    def test_pool_order_is_bound_to_one_authentication_profile(self):
        names = ["connectionCreatedEvent", "connectionClosedEvent", "connectionCheckOutFailedEvent",
                 "poolClearedEvent"]
        plan = lb.program(*lb.SECURE)
        paths = difference.failed_paths(plan, {"eventOrder": names})
        self.assertEqual(len(paths), 4)
        self.assertEqual(paths[-1], "/tests/2/expectEvents/0/events/3")
        for other in (names[::-1], names[:3], names * 2):
            with self.assertRaisesRegex(ValueError, "pool event order"):
                difference.failed_paths(plan, {"eventOrder": other})
        with self.assertRaises(ValueError):
            difference.failed_paths(self.plan, {"eventOrder": names})

    def test_specific_history_overrides_and_conditional_controls(self):
        cases, required = self.inventory
        for field in ("observerHistory", "serverHistory", "helperHistory"):
            row, items, _, _ = next(c for c in cases.values()
                                    if any(l == field and n != c[0]["history"] for _, l, n in c[1]))
            site, _, name = next(x for x in items if x[1] == field)
            self.assertEqual(name, site[field])
            self.assertIn(name, required)
        for field in ("controlHistory", "explicitHistory"):
            key, case = next((k, c) for k, c in cases.items() if c[-1] and c[-1][0] == field and c[1])
            name = case[-1][1]
            links = [dict(self.links[0], histories=[name])]
            summary = evidence.collect({key: case}, {name}, self.report, links)
            self.assertEqual(summary["siteCounts"], {"gated": len(case[1])})
            self.assertEqual(summary["separateControls"], {field: {"matched": 1}})
            self.suite["failures"] = [{"history": name}]
            lookup = evidence.collect({key: case}, {name}, self.report, links, lookup=key)
            self.assertEqual(lookup["separateControl"]["status"], "unconfirmed")
            self.assertTrue(all(s["verdict"] == "gated" for s in lookup["sites"]))
            self.suite["failures"] = []

    def test_application_success_does_not_supply_an_observer_verdict(self):
        row = {"suite": "a.json", "testIndex": 0, "gate": "candidate", "history": "main"}
        entry = {**row, "sites": [{"status": "modeled", "kind": "events", "path": "/tests/0/expectEvents/0/events/0",
                                 "observerHistory": self.plan.name},
                                {"status": "ignored", "kind": "ignored", "path": "/tests/0/operations/0"}]}
        cases, required = evidence.prepare([row], [entry], [])
        self.assertEqual(required, {self.plan.name})
        self.suite["failures"] = [{"history": self.plan.name}]
        result = evidence.collect(cases, required, self.report, self.links)
        self.assertEqual(result["siteCounts"], {"unconfirmed": 1, "ignored": 1})
        entry["sites"][0]["serverHistory"] = "main"
        with self.assertRaisesRegex(ValueError, "ambiguous assertion"):
            evidence.prepare([row], [entry], [])

    def test_independent_comparisons_remain_visible(self):
        probe = {"rule": "another", "step": 1, "matched": False, "history": self.plan.name}
        self.suite["publishedChecks"] = [probe]
        detail = evidence.collect(*self.inputs, self.report, self.links, lookup=self.key)
        first = detail["sites"][0]
        self.assertEqual(first["verdict"], "matched")
        self.assertEqual(first["evidence"][0]["independentDifferences"], [{"rule": "another", "step": 1}])
        self.suite["publishedExamples"] = [{**probe, "suite": self.key[0], "path": first["path"]}]
        audit = evidence.collect(*self.inputs, self.report, self.links)
        self.assertEqual(audit["siteCounts"], {"unconfirmed": 9})
