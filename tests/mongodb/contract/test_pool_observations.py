"""Keep public pool events distinct from failpoint activity on the server."""

from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

from mongo80 import pool_recovery as model
from mongo80.terms import Long, Violation
import pool_observations as samples
import reference_report
import run


def observed(plan, start=7):
    step, = plan.steps
    keys = step.expect
    times = step.request["install"]["mode"]["times"]
    result = {"install": {"ok": 1, "count": Long(start)}, "off": {"ok": 1, "count": Long(start + times)},
              "before": True, "after": True, "outcome": deepcopy(keys["outcome"])}
    if "waitCount" in keys:
        result.update(unknown=True, waitCount=1)
    if "finalCount" in keys:
        result.update(finalCount=keys["finalCount"])
    if "elapsedMS" in keys:
        result.update(elapsedMS=Long(step.request["intervalMS"]))
    return result


class CounterReports(unittest.TestCase):
    def setUp(self):
        self.plan = model.compile_program(model.monitor.NETWORK, 1)
        self.step, = self.plan.steps

    def test_event_wait_and_final_count_are_not_server_entries(self):
        plans = [p for p in model.installed() if samples.eligible(p.steps[0])]
        self.assertEqual(len(plans), 4)
        rows = []
        for p in plans:
            reply = observed(p)
            row = samples.observe(p, reply, {})
            self.assertEqual(row["start"], 7)
            self.assertEqual(row["end"] - row["start"], p.steps[0].request["install"]["mode"]["times"])
            self.assertEqual("waitCount" in row, "unknown" in reply)
            self.assertEqual("finalCount" in row, "finalCount" in reply)
            samples.validate(p.steps[0], p.name, row, mismatch=False)
            rows.append(row)
        expected = [(p.name, 1, p.steps[0]) for p in plans]
        self.assertEqual(samples.summarize(list(reversed(rows)), expected), sorted(rows, key=lambda r: r["history"]))
        for malformed in (None, rows[1:], [*rows, rows[0]], [*rows[1:], rows[1]]):
            with self.assertRaises(ValueError):
                samples.summarize(malformed, expected)

    def test_atomic_mismatch_requires_clean_envelopes_events_and_both_batches(self):
        env = {}
        reply = observed(self.plan)
        reply["off"]["count"] = Long(12)
        with self.assertRaises(samples.CounterMismatch) as result:
            samples.observe(self.plan, reply, env)
        self.assertEqual(env, {})
        self.assertEqual(result.exception.counts,
                         {"history": self.plan.name, "start": 7, "end": 12, "waitCount": 1})
        for change in ({"waitCount": 0}, {"waitCount": True}, {"unknown": False}, {"before": False},
                       {"after": False}, {"outcome": reply["outcome"][:-1]}, {"off": {"ok": 1, "count": 4.0}},
                       {"off": {"ok": 0, "count": 12}}, {"install": {"ok": 1, "count": -1}}):
            with self.assertRaises(Violation) as error:
                samples.observe(self.plan, {**reply, **change}, env)
            self.assertIsNot(type(error.exception), samples.CounterMismatch)
            self.assertEqual(env, {})
        with self.assertRaises(ValueError):
            samples.observe(replace(self.plan, name="wrong"), reply, env)

    def test_absolute_count_can_equal_five_on_success_or_failure(self):
        self.assertEqual(samples.observe(self.plan, observed(self.plan, 1), {})["end"], 5)
        bad = observed(self.plan, 0)
        bad["off"]["count"] = 5
        with self.assertRaises(samples.CounterMismatch) as result:
            samples.observe(self.plan, bad, {})
        counts = result.exception.counts
        samples.validate(self.step, self.plan.name, counts, mismatch=True)
        with self.assertRaises(ValueError):
            samples.validate(self.step, self.plan.name, counts, mismatch=False)

    def test_rejected_step_gets_no_passing_credit_or_duplicate_observation(self):
        rows = []
        counts = {"history": self.plan.name, "start": 7, "end": 12, "waitCount": 1}
        with patch("builtins.print"):
            run.record_failure("mongodb", rows, self.plan, 1, self.step, samples.CounterMismatch(counts))
        report = {**run.empty_counts(), "inapplicable": [], "histories": 1, "steps": 1,
                  "additionalReplicaBootstraps": 0, "deploymentHistories": {self.plan.profile: 1},
                  "failures": rows, "offlineChecks": {"tests": 1}}

        def audit(delta):
            return reference_report.server_summary([self.plan], {**report, **delta}, {})

        summary = audit({})
        self.assertEqual(summary["steps"]["failed"], 1)
        self.assertEqual(summary["steps"]["passed"], 0)
        self.assertEqual(summary["recoveryCounts"], [])
        self.assertEqual(summary["failures"][0]["recoveryCounts"], counts)
        for change in ({"history": "another"}, {"end": 11}, {"end": -1}, {"end": 2**63},
                       {"start": False}, {"waitCount": 0}, {"finalCount": 1}, {"payload": "discard"}):
            with self.assertRaises(ValueError):
                audit({"failures": [{**rows[0], "recoveryCounts": {**counts, **change}}]})
        for delta in ({"recoveryCounts": [counts]}, {"failures": [{**rows[0], "type": "violation"}]}):
            with self.assertRaises(ValueError):
                audit(delta)
