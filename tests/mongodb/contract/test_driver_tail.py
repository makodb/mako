"""Private driver continuation evidence never replaces the public obligation."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver_model
import driver_tail
from mongo80 import grid_streams, socket_calls, uri_parser
from mongo80.terms import Long
import reference_report


class PrivateTail(unittest.TestCase):
    @staticmethod
    def uri(missing=False):
        for plan in contract.local_cases()[uri_parser.SUITE]:
            guard = driver_tail.condition(plan, 1)
            if guard is not None and guard.missing_uri == missing:
                if missing:
                    values = [{"warned": False, "success": False, "events": []} for _ in plan.steps]
                else:
                    values = [dict(s.expect.fields) for s in plan.steps]
                values[0] = {**guard.expect.fields}
                return plan, values
        raise AssertionError("no matching URI condition")

    @staticmethod
    def evaluate(plan, observations):
        report = {"suite": uri_parser.SUITE, "cases": {}, "failures": []}
        with patch("driver.invoke_parser", return_value=observations), patch("builtins.print"):
            driver_model.evaluate(None, [(None, plan, ())], report)
        return report

    def test_only_pinned_full_plans_can_continue(self):
        guards = driver_tail.conditions()
        self.assertEqual(sum(g.missing_uri for g in guards.values()), 32)
        topology = {key for key in guards if key[0].startswith("driver-library-")}
        self.assertEqual(len(topology), 140)
        self.assertEqual(sum(k.startswith("driver-library-rtt-") for k, n in topology), 4)
        self.assertIn(("bson-objectid-cached", 2), guards)
        retry = {key for key in guards if key[0].startswith("peer_retry_clock_")}
        self.assertEqual(len(retry), 14)
        self.assertEqual(sum(not g.missing_uri for key, g in guards.items() if key not in topology | retry), 12)
        plan, values = self.uri()
        self.assertIsNone(driver_tail.condition(plan, 2))
        bad = replace(plan.steps[0], expect=replace(plan.steps[0].expect,
                                                   fields={**plan.steps[0].expect.fields, "success": 1}))
        altered = replace(plan, steps=(bad, *plan.steps[1:]))
        self.assertEqual(plan, altered)  # Python equates True and 1.
        self.assertIsNone(driver_tail.condition(altered, 1))
        self.assertIsNone(driver_tail.condition(replace(plan, steps=plan.steps[:-1]), 1))
        self.assertIsNone(driver_tail.diagnose(plan, 1, [{**values[0], "hasError": True}, *values[1:]], {}))

    def test_warned_discrepancy_checks_original_getter_and_cleanup(self):
        plan, values = self.uri()
        report = self.evaluate(plan, values)
        result = reference_report.driver_summary([plan], report)
        self.assertEqual(result["failed"], 1)
        self.assertEqual(result["calls"]["matched"], 2)
        self.assertEqual(result["failures"][0]["matchedAfterFailure"], 2)
        self.assertEqual(result["failures"][0]["callMismatch"]["step"], 1)
        for n in (2, 3):
            broken = values.copy()
            broken[n - 1] = {**broken[n - 1], "success": False}
            report = self.evaluate(plan, broken)
            result = reference_report.driver_summary([plan], report)
            self.assertEqual(result["calls"]["failed"], 2)
            self.assertEqual(result["calls"]["matched"], n - 2)
            self.assertEqual(result["calls"]["uncheckedAfterFailure"], 3 - n)
            self.assertEqual(result["failures"][0]["postFailure"]["mismatch"]["step"], n)
            self.assertEqual(result["failed"], 1)

    def test_missing_handle_requires_matching_rejection_and_inert_calls(self):
        plan, values = self.uri(missing=True)
        self.assertIsNone(driver_tail.diagnose(plan, 1, values[:-1], {}))
        report = self.evaluate(plan, values)
        result = reference_report.driver_summary([plan], report)
        self.assertEqual(result["calls"]["matched"], 0)
        self.assertEqual(result["calls"]["blockedByMissingURI"], len(values) - 1)
        self.assertEqual(result["calls"]["uncheckedAfterFailure"], 0)
        for i, change in ((0, {"success": True}), (0, {"hasError": 1}), (1, {"success": True}),
                          (1, {"warned": True}), (-1, {"value": "not empty"})):
            changed = values.copy()
            changed[i] = {**changed[i], **change}
            self.assertIsNone(driver_tail.diagnose(plan, 1, changed, {}))
        report["failures"][0]["postFailure"]["mismatch"] = driver_tail.position(2, plan.steps[1])
        with self.assertRaises(ValueError):
            reference_report.driver_summary([plan], report)

    def test_invalid_diagnostic_sites_and_unsourced_claims(self):
        plan, values = self.uri()
        report = self.evaluate(plan, values)
        failure = report["failures"][0]
        guard = failure["postFailure"]
        for change in ({"condition": "other"}, {"matched": 2}, {"mismatch": failure["callMismatch"]},
                       {"mismatch": {**driver_tail.position(2, plan.steps[1]), "rules": []}}):
            failure["postFailure"] = {**guard, **change}
            with self.assertRaises(ValueError):
                reference_report.driver_summary([plan], report)
        failure.pop("callMismatch")
        failure["postFailure"] = guard
        with self.assertRaises(ValueError):
            reference_report.driver_summary([plan], report)
        values[0] = dict(plan.steps[0].expect.fields)
        good = self.evaluate(plan, values)
        good["cases"][plan.name]["postFailure"] = guard
        with self.assertRaises(ValueError):
            reference_report.driver_summary([plan], good)

    def test_listener_cleanup_only_after_typed_null_accept_and_guard(self):
        plan = socket_calls.deadline("ms")
        values = [dict(s.expect.fields) for s in plan.steps]
        values[6].update(guardExpired=True, elapsedMS=Long(1000))
        with self.assertRaises(driver_model.CallMismatch) as failure:
            driver_model.check_calls(plan, values)
        self.assertEqual(failure.exception.tail, {"condition": "interruptedAccept"})
        for change in ({"value": True}, {"elapsedMS": Long(1)}, {"guardExpired": 1}):
            bad = values.copy()
            bad[6] = {**bad[6], **change}
            self.assertIsNone(driver_tail.diagnose(plan, 7, bad, {}))

    def test_stream_status_cannot_hide_file_identity_failure(self):
        for op in ("close", "flush"):
            plan, _ = grid_streams.Case(op).compile()
            release, _ = grid_streams.Case(op, True).compile()
            values = [dict(s.expect.fields) for s in release.steps]
            values[5]["id"] = "wrong file"
            tail = driver_tail.diagnose(plan, 4, values, {})
            self.assertEqual(tail, {"condition": release.name, "mismatch": driver_tail.position(6, plan.steps[5])})
            values[3]["success"] = True
            self.assertIsNone(driver_tail.diagnose(plan, 4, values, {}))
