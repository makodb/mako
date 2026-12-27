from copy import deepcopy
from dataclasses import replace
import json
from pathlib import Path
import tempfile
import unittest

import command_evidence
import reference_report as audit
from mongo80.terms import History, SourceReview, Step, fail, ok


class ReferenceReport(unittest.TestCase):
    def setUp(self):
        self.step = Step(("ping.test",), {"ping": 1, "$db": "admin"}, ok())
        self.plan = History("case", (self.step,) * 3)
        self.report = {"target": "mongodb", "suite": "all", "timeUTC": "2026-12-23T01:00:00+00:00",
                       "specSHA256": "a" * 64, "harnessSHA256": "b" * 64, "historySHA256": {"case": "d" * 64},
                       "binarySHA256": "f" * 64, "histories": 1, "steps": 3, "deploymentHistories": {"standalone": 1},
                       "inapplicable": [], "blocked": [], "additionalReplicaBootstraps": 0, "passedHistories": 0,
                       "offlineChecks": {"tests": 1}, "mandatoryReviews": {}, "publishedExamples": [], "sourceReviews": [],
                       "passedSteps": 1, "passingWitnesses": {"ping.test": 1}, "verdict": "failed",
                       "failures": [{"history": "case", "step": 2, "profile": "standalone", "command": "ping",
                                     "obligations": ["ping.test"], "reason": "private diagnostic", "type": "violation"}]}
        self.key = ("mongodb", "all")
        self.rules = {"ping.test": {"layer": "server"}}

    def test_failure_stops_credit_before_later_steps(self):
        r = audit.audit_one(self.key, [self.plan], self.report, self.rules, self.report["historySHA256"])
        self.assertEqual(r["steps"], {"total": 3, "passed": 1, "failed": 1, "uncheckedAfterFailure": 1,
                                      "unconfirmed": 0, "blocked": 0})
        self.assertEqual(r["uncheckedPositions"],
                         [{"history": "case", "profile": "standalone", "command": "ping", "step": 3}])
        with self.assertRaisesRegex(ValueError, "schedule"):
            audit.unexamined([self.plan], r["failures"], 2)
        self.assertNotIn("private diagnostic", json.dumps(r))
        self.assertEqual(r["failed"], 1)
        for edit in ({"passedSteps": 2}, {"histories": 2}, {"blocked": ["case"]}, {"inapplicable": ["case"]},
                     {"passingWitnesses": {"ping.test": 2}}, {"verdict": "passed"},
                     {"mandatoryReviews": {"ping.test": "absent"}}, {"historySHA256": {"case": "9" * 64}}):
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                audit.audit_one(self.key, [self.plan], {**self.report, **edit}, self.rules,
                                self.report["historySHA256"])

    def test_rule_gap_keeps_the_rejected_step_and_unexamined_tail(self):
        report = self.report
        result = audit.summarize({self.key: [self.plan]}, {self.key: ("0" * 64, report)},
                                 report["specSHA256"], report["harnessSHA256"], self.rules,
                                 report["historySHA256"], {"mongod": report["binarySHA256"]})
        rules = result["ruleEvidence"]
        self.assertEqual((rules["scheduled"], rules["withCredit"], rules["allSites"]), (1, 1, 0))
        gap = rules["gaps"]["ping.test"]
        self.assertEqual((gap["planned"], gap["passed"]), (3, 1))
        self.assertEqual(gap["profiles"], {"standalone": 2})
        self.assertEqual(gap["firstUncredited"]["steps"]["step"], 2)
        self.assertNotIn("private diagnostic", json.dumps(result))

    def test_failures_must_belong_to_the_reported_step(self):
        for edit in ({"command": "drop"}, {"obligations": []}, {"type": "unknown"}, {"history": "different"},
                     {"step": 4}, {"step": True}, {"profile": "router"}):
            changed = deepcopy(self.report)
            changed["failures"][0].update(edit)
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                audit.server_summary([self.plan], changed, {})

    def test_audited_positions_include_no_diagnostics_or_shortcuts(self):
        sites = command_evidence.Sites({"all": [self.plan]})
        with self.assertRaises(ValueError):
            list(sites.entries())
        audit.audit_one(self.key, [self.plan], self.report, self.rules, self.report["historySHA256"], sites)
        self.assertEqual([ok for _, ok, _ in sites.entries()], [True, False, False])
        sites.record("all", self.plan, 3, {1})
        self.assertEqual([ok for _, ok, _ in sites.entries()], [False, False, False])
        sites.record("all", self.plan, 3, set())
        self.assertEqual([ok for _, ok, _ in sites.entries()], [False, False, False])
        self.assertNotIn("diagnostic", json.dumps([s for _, _, s in sites.entries()]))
        with self.assertRaises(ValueError):
            sites.record("all", self.plan, 2, {3})
        with self.assertRaises(ValueError):
            sites.record("all", replace(self.plan, steps=(self.step,)), 1, set())
        with self.assertRaises(ValueError):
            command_evidence.Sites({"all": [self.plan], "extra": [self.plan]})

    def test_unconfirmed_writes_and_blocked_copies_earn_nothing(self):
        silent = replace(self.step, expect=None, flags=2)
        plan = replace(self.plan, steps=(silent, self.step, self.step))
        for blocked in (False, True):
            sites = command_evidence.Sites({"all": [plan]})
            report = {**self.report, "passedSteps": 0, "passingWitnesses": {}}
            if blocked:
                report.update(blocked=["case"], failures=[{"type": "startup", "profile": "standalone", "step": 0,
                                                          "history": "case", "command": None, "obligations": []}])
            audit.server_summary([plan], report, {}, sites)
            self.assertEqual([ok for _, ok, _ in sites.entries()], [False] * 3)

    def test_a_failed_positive_is_not_replaced_by_a_passing_rejection(self):
        classify = command_evidence.classify
        self.assertEqual(classify([(True, False), (False, True)]), "missedPositive")
        self.assertEqual(classify([(True, False), (True, True)]), "passedPositive")
        self.assertEqual(classify([(False, False)]), "missedOtherOnly")
        self.assertEqual(classify([(False, True)]), "passedOtherOnly")
        self.assertEqual(classify([]), "noSite")

    def test_unacknowledged_step_and_startup_blocks(self):
        silent = replace(self.step, expect=None, flags=2)
        plan = replace(self.plan, steps=(silent, self.step, self.step))
        report = {**self.report, "passedSteps": 0, "passingWitnesses": {}}
        result = audit.server_summary([plan], report, {})
        self.assertEqual(result["steps"]["unconfirmed"], 1)
        report.update(blocked=["case"], failures=[{"type": "startup", "profile": "standalone", "step": 0,
                                                  "command": None, "history": "case", "obligations": []}])
        result = audit.server_summary([plan], report, {})
        self.assertEqual(result["steps"]["blocked"], 3)
        self.assertEqual(result["failed"], 0)

    def test_secondary_checks_cannot_be_omitted_or_substituted(self):
        step = replace(self.step, review=SourceReview("extra", fail(2)))
        plan = replace(self.plan, steps=(step, self.step, self.step))
        registry = {"extra": {"publishedAgainst": "ping.test"}}
        probe = {"history": "case", "step": 1, "rule": "extra", "against": "ping.test", "matched": False}
        r = audit.server_summary([plan], {**self.report, "publishedChecks": [probe]}, registry)
        self.assertEqual(r["probes"]["publishedChecks"], {"checked": 1, "matched": 0})
        for edit in ({"sourceReviews": [probe]}, {"publishedChecks": [probe, probe]},
                     {"publishedChecks": [{**probe, "matched": 0}]}, {}):
            with self.assertRaises(ValueError):
                audit.server_summary([plan], {**self.report, **edit}, registry)

    def test_no_case_filter_mixed_target_wrong_digest_or_duplicate_names(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            directory = root / "mongodb"
            directory.mkdir()
            select = lambda: audit.select(root, {self.key: [self.plan]}, self.report["historySHA256"],
                                          self.report["specSHA256"], self.report["harnessSHA256"])
            for n, edit in enumerate(({"target": "other"}, {"specSHA256": "b" * 64}, {"harnessSHA256": "e" * 64},
                                      {"historySHA256": {}}, {"historySHA256": {"case": "a" * 64}})):
                (directory / f"ineligible{n}.json").write_text(json.dumps({**self.report, **edit}))
            with self.assertRaisesRegex(ValueError, "missing complete"):
                select()
            (directory / "prior.json").write_text(json.dumps({**self.report, "verdict": "passed",
                                                              "timeUTC": "2026-12-23T00:59:00+00:00"}))
            (directory / "recent.json").write_text(json.dumps(self.report))
            self.assertEqual(select()[self.key][1]["verdict"], "failed")
            (directory / "collision.json").write_text(json.dumps({**self.report, "steps": 0}))
            with self.assertRaisesRegex(ValueError, "ambiguous"):
                select()
        with self.assertRaisesRegex(ValueError, "duplicate report key"):
            audit.unique([("cases", {}), ("cases", {})])

    def test_private_peer_failure_is_one_program_without_inventing_a_step(self):
        f = {"case": "case", "rules": ["ping.test"], "reason": "private"}
        result = audit.driver_summary([self.plan], {"cases": {}, "failures": [f]})
        self.assertEqual(result["failed"], 1)
        self.assertNotIn("steps", result)
        self.assertNotIn("private", json.dumps(result))
        for bad in ({"cases": {}, "failures": []}, {"cases": {}, "failures": [f, f]},
                    {"cases": {"case": f}, "failures": [f]}, {"cases": {"case": {"rules": []}}, "failures": []}):
            with self.assertRaises(ValueError):
                audit.driver_summary([self.plan], bad)

    def test_mixed_revisions_fail_even_with_identical_history_ids(self):
        for field in ("harnessSHA256", "specSHA256", "binarySHA256"):
            with self.subTest(key=field), self.assertRaises(ValueError):
                audit.summarize({self.key: [self.plan]}, {self.key: ("1" * 64, {**self.report, field: "0" * 64})},
                                self.report["specSHA256"], self.report["harnessSHA256"], self.rules,
                                self.report["historySHA256"], {"mongod": self.report["binarySHA256"]})
