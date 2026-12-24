"""Diagnostic C call positions never grant credit to a failed private program."""

from dataclasses import replace
import json
import unittest
from unittest.mock import patch

import driver_model
import reference_report
import rule_evidence
from mongo80.client import Call, ClientHistory
from mongo80.terms import Bind, Contains, Kind, Ref, Violation


class PrivateCallEvidence(unittest.TestCase):
    def setUp(self):
        first = Call(("open",), None, {"api": "open"}, Contains({"token": Bind("t", Kind.POSITIVE)}))
        use = Call(("use", "common"), None, {"api": "read"}, Contains({"token": Ref("t", Kind.POSITIVE)}))
        last = Call(("end",), None, {"api": "close"}, Contains({"success": True}))
        self.plan = ClientHistory("input", (first, use, last))
        self.good = [{"token": 2}, {"token": 2}, {"success": True}]
        self.bad = [self.good[0], {"token": "sensitive"}, self.good[2]]
        self.site = {"step": 2, "api": "read", "rules": ["use", "common"]}
        self.rules = sorted(r for step in self.plan.steps for r in step.rules)

    def run_local(self, values):
        report = {"suite": "input", "cases": {}, "failures": []}
        with (patch.object(driver_model, "local_plans", return_value=[self.plan]),
              patch.object(driver_model.driver, "invoke_local", return_value=values),
              patch("builtins.print")):
            driver_model.evaluate(None, [(None, self.plan, ())], report)
        return report

    def test_verified_prefix_is_distinct_from_whole_program_credit(self):
        result = self.run_local(self.bad)
        failure, = result["failures"]
        self.assertEqual(failure["callMismatch"], self.site)
        summary = reference_report.driver_summary([self.plan], result)
        self.assertEqual(summary["calls"], {"total": 3, "matched": 1, "failed": 1,
                                             "uncheckedAfterFailure": 1, "unattributed": 0,
                                             "blockedByMissingURI": 0})
        self.assertEqual(summary["failures"][0]["unexaminedTail"], 1)
        self.assertNotIn("sensitive", json.dumps(summary))
        self.assertNotIn("reason", json.dumps(summary))
        credits = rule_evidence.Credits()
        credits.driver([self.plan], result)
        ledger = credits.summary({name: {"layer": "client"} for name in self.rules})
        self.assertEqual(ledger["withCredit"], 0)
        self.assertEqual(len(ledger["gaps"]), 4)

    def test_complete_call_stream_and_binding_required(self):
        for values in (self.good[:-1], [*self.good, {}]):
            with self.assertRaisesRegex(Violation, "incomplete"):
                driver_model.check_calls(self.plan, values)
            report = self.run_local(values)
            self.assertNotIn("callMismatch", report["failures"][0])
            counts = reference_report.driver_summary([self.plan], report)["calls"]
            self.assertEqual(counts["unattributed"], 3)
            self.assertEqual(counts["matched"], 0)
        self.assertEqual(driver_model.check_calls(self.plan, self.good), {"t": 2})
        done = self.run_local(self.good)
        self.assertEqual(done["cases"]["input"]["checkedCalls"], 3)
        self.assertEqual(reference_report.driver_summary([self.plan], done)["calls"]["matched"], 3)

    def test_first_and_last_failure_boundaries(self):
        for index, wrong in ((0, {"token": False}), (2, {"success": 1})):
            observations = self.good.copy()
            observations[index] = wrong
            report = self.run_local(observations)
            result = reference_report.driver_summary([self.plan], report)
            self.assertEqual(result["calls"]["matched"], index)
            self.assertEqual(result["calls"]["uncheckedAfterFailure"], 2 - index)
            self.assertEqual(result["failures"][0]["callMismatch"]["step"], index + 1)

    def test_peer_error_and_admission_failure_have_no_call_position(self):
        for reason in ("failure during call 2", "peer request"):
            report = {"cases": {}, "failures": []}
            with (patch.object(driver_model, "exercise", side_effect=Violation(reason)), patch("builtins.print")):
                driver_model.evaluate(None, [(object(), self.plan, ())], report)
            counts = reference_report.driver_summary([self.plan], report)["calls"]
            self.assertEqual((counts["unattributed"], counts["failed"]), (3, 0))

    def test_verify_preceding_peer_event_count_without_inventing_a_call(self):
        peer = replace(self.plan.steps[1], expect=Contains({"events": [{"name": "find"}]}))
        plan = replace(self.plan, steps=(peer,))
        for valid, phase, prior in ((True, "handshake", 0), (True, "request", 0), (True, "extra", 1),
                                    (False, "handshake", 1), (False, "request", 1), (False, "extra", 0),
                                    (False, "request", False), (False, "response", 1)):
            error = driver_model.PeerMismatch("private", phase, prior)
            report = {"suite": "exhaust", "cases": {}, "failures": []}
            with patch.object(driver_model, "exercise", side_effect=error), patch("builtins.print"):
                driver_model.evaluate(None, [(object(), plan, ())], report)
            if not valid:
                with self.assertRaises(ValueError):
                    reference_report.driver_summary([plan], report)
                continue
            result = reference_report.driver_summary([plan], report)
            self.assertEqual(result["failures"][0]["peerMismatch"], {"phase": phase, "prior": prior})
            self.assertNotIn("private", json.dumps(result))
            self.assertEqual(result["calls"]["unattributed"], 1)
            with self.assertRaises(ValueError):
                reference_report.driver_summary([plan], {**report, "suite": "uri-parser"})
            report["failures"][0]["callMismatch"] = {"step": 1, "api": "read", "rules": list(peer.rules)}
            with self.assertRaises(ValueError):
                reference_report.driver_summary([plan], report)

    def test_reject_duplicate_or_misattributed_results(self):
        success = self.run_local(self.good)
        for bad in ({"checkedCalls": 2}, {"checkedCalls": True}, {"callMismatch": self.site}):
            row = {**success["cases"]["input"], **bad}
            with self.assertRaises(ValueError):
                reference_report.driver_summary([self.plan], {"cases": {"input": row}, "failures": []})
        with self.assertRaises(ValueError):
            reference_report.driver_summary([self.plan] * 2, success)
        report = self.run_local(self.bad)
        failure, = report["failures"]
        for change in ({"api": "open"}, {"step": True}, {"step": 0}, {"step": 4},
                       {"rules": ["common", "use"]}, {"rules": ["use"]}, {"reason": "leak"}):
            failure["callMismatch"] = {**self.site, **change}
            with self.assertRaises(ValueError):
                reference_report.driver_summary([self.plan], report)
        failure["callMismatch"] = self.site
        failure["checkedCalls"] = 1
        with self.assertRaises(ValueError):
            reference_report.driver_summary([self.plan], report)
        failure.pop("checkedCalls")
        altered = replace(self.plan, steps=self.plan.steps[1:] + self.plan.steps[:1])
        with self.assertRaises(ValueError):
            reference_report.driver_summary([altered], report)
