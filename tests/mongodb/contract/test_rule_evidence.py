"""Scheduled rule credit is conservative and independent across channels."""

from types import SimpleNamespace
import unittest

import operator_usage
from rule_evidence import Credits
from mongo80.client import Call, PublishedCall
from mongo80.terms import Contains, History, IfPresent, SourceReview, Step, ok


def probes(rule, *values):
    return [{"history": "one", "step": 1, "rule": rule, "matched": value} for value in values]


class RuleEvidence(unittest.TestCase):
    def test_primary_and_separate_checks_can_disagree(self):
        p = History("one", (Step(("wire", "condition"), {"ping": 1}, ok(),
                                 review=SourceReview("public", ok(extra=True))),))
        report = {"passingWitnesses": {"wire": 2, "condition": 2}, "publishedExamples": [], "sourceReviews": [],
                  "suite": "all", "publishedChecks": probes("public", True, False)}
        evidence = Credits()
        evidence.server([p, p], report, [(p.name, 1, p.steps[0])] * 2)
        registry = {key: {"layer": "server"} for key in ("condition", "public", "future", "wire")}
        result = evidence.summary(registry)
        self.assertEqual(result["unscheduled"], ["future"])
        self.assertEqual(result["layers"]["server"], {"some": 1, "all": 2, "unscheduled": 1})
        gap = result["gaps"]["public"]
        self.assertEqual(gap["profiles"], {"standalone": 1})
        self.assertEqual(gap["channels"], {"probes": 1})
        self.assertEqual((gap["passed"], gap["planned"]), (1, 2))
        self.assertEqual(gap["firstUncredited"]["probes"],
                         {"suite": "all", "profile": "standalone", "history": "one", "step": 1})
        self.assertEqual(result["profiles"]["standalone"]["allSites"], 2)
        with self.assertRaisesRegex(ValueError, "unsourced"):
            evidence.summary({})

    def test_public_example_must_match_to_count_separately(self):
        call = Call(("call",), "ping", {"api": "test"}, Contains({"events": []}))
        example = PublishedCall.alongside(call, "suite", "case", "example", flag=True)
        plans = [SimpleNamespace(steps=[example], profile="shard", name="one")] * 2
        evidence = Credits()
        results = probes("example", False, True)
        report = {"passingWitnesses": {"call": 2, "example": 1}, "publishedExamples": results,
                  "publishedChecks": [], "sourceReviews": []}
        report["suite"] = "all"
        observed = [("one", 1, example)] * 2
        evidence.server(plans, report, observed)
        stats = evidence.summary({k: {"layer": "client"} for k in ("call", "example")})
        self.assertEqual(stats["channels"]["steps"],
                         {"rules": 1, "planned": 2, "passed": 2, "withCredit": 1, "allSites": 1})
        self.assertEqual(set(stats["gaps"]), {"example"})
        self.assertEqual(stats["gaps"]["example"]["channels"], {"examples": 1})
        self.assertEqual(stats["channels"]["examples"]["planned"], 2)
        with self.assertRaisesRegex(ValueError, "unscheduled"):
            Credits().server(plans[:1], report, observed)
        with self.assertRaisesRegex(ValueError, "inconsistent primary"):
            Credits().server(plans, {**report, "passingWitnesses": {}}, observed)

    def test_failed_primary_with_a_passing_probe(self):
        step = Step(("command",), {"ping": 1}, ok(), review=SourceReview("other", ok()))
        plan = History("one", (step,))
        evidence = Credits()
        evidence.server([plan], {"passingWitnesses": {}, "publishedExamples": [], "suite": "all",
                                 "sourceReviews": probes("other", True)}, [])
        stats = evidence.summary({k: {"layer": "wire"} for k in ("command", "other")})
        self.assertEqual(stats["withCredit"], 1)
        self.assertEqual(set(stats["gaps"]), {"command"})
        self.assertEqual(stats["layers"]["wire"], {"all": 1, "none": 1})

    def test_unobserved_probe_never_gets_credit(self):
        step = Step(("command",), {"ping": 1}, ok(), review=SourceReview("other", ok()))
        p = History("unseen", (step,))
        evidence = Credits()
        evidence.server([p], {"passingWitnesses": {}, "publishedExamples": [], "publishedChecks": [],
                              "sourceReviews": [], "suite": "all"}, [])
        stats = evidence.summary({k: {"layer": "server"} for k in ("command", "other")})
        self.assertEqual(stats["withCredit"], 0)
        self.assertEqual(stats["layers"]["server"], {"none": 2})
        self.assertEqual(stats["gaps"]["other"]["channels"], {"probes": 1})

    def test_program_counts_once_and_never_claims_partial_calls(self):
        step = SimpleNamespace(rules=("call",))
        programs = [SimpleNamespace(name=n, steps=(step, step)) for n in ("good", "bad")]
        evidence = Credits()
        evidence.driver(programs, {"suite": "local", "cases": {"good": {}}})
        result = evidence.summary({"call": {"layer": "client"}})
        gap = result["gaps"]["call"]
        self.assertEqual(gap["channels"], {"programs": 1})
        self.assertEqual((gap["planned"], gap["passed"]), (2, 1))
        self.assertEqual(gap["firstUncredited"]["programs"],
                         {"suite": "local", "profile": "driver-model/local", "history": "bad"})

    def test_operators_require_their_own_channel_and_successful_position(self):
        query = {"find": "data", "filter": {"$and": [{"a": {"$gt": 5}}, {"b": {"$gt": 2}}]}}
        raw = Step(("select",), query, ok())
        event = {"name": "find", "command": Contains(query)}
        call = Call(("client",), "find", {"api": "example"}, Contains({"events": [event]}))
        optional = Call(("client",), "find", {"api": "example"}, Contains({"events": [IfPresent(event)]}))
        site = {"history": "x", "step": 2}
        report = operator_usage.audit([(raw, False, site), (optional, True, site), (call, True, site)])
        row = report["formsWithGaps"]["query $gt"]
        self.assertEqual(row["planned"], {"ok": 1, "requiredC": 1})
        self.assertEqual(row["passed"], {"requiredC": 1})
        self.assertEqual(row["firstUncredited"]["ok"], {**site, "command": "find"})
        other = operator_usage.audit([(raw, True, site), (optional, True, site)])
        self.assertEqual(other["formsWithGaps"]["query $gt"]["passed"], {"ok": 1})
