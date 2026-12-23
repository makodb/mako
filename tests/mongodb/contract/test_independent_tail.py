"""A failed predicate never earns credit from an independent follow-up."""

from contextlib import nullcontext, redirect_stdout
from copy import deepcopy
from dataclasses import replace
import io
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import reference_report
import run
import wire
from mongo80 import owners, rotation
from mongo80.terms import Bind, History, Kind, Step, Violation, check, ok


class IndependentTail(unittest.TestCase):
    def setUp(self):
        q = {"aggregate": "items", "pipeline": [{"$project": {"v": 1}}], "cursor": {}, "$db": "example"}
        self.query = Step(("aggregate.read",), q, ok(value=2))
        self.read = Step(("final.read",), {"find": "items", "sort": {"_id": 1}, "$db": "example"}, ok(n=1))
        self.plan = History("independent", (self.query, self.query, self.read))

    def execute(self, responses):
        server = SimpleNamespace(profile="standalone", port=1)
        report = dict(run.empty_counts(), inapplicable=[], histories=1, steps=3, additionalReplicaBootstraps=0,
                      deploymentHistories={"standalone": 1}, offlineChecks={"tests": 1})
        with redirect_stdout(io.StringIO()), patch.object(wire, "connect", return_value=nullcontext()), \
                patch.object(wire, "observe", side_effect=responses) as call:
            run.execute("mongodb", [self.plan], server, report, None)
        return report, call.call_count

    def test_two_failures_keep_the_final_check_and_cannot_pass_the_history(self):
        report, calls = self.execute([{"ok": 1, "value": 3}, {"ok": 0, "code": 42}, {"ok": 1, "n": 1}])
        self.assertEqual(calls, 3)
        self.assertEqual(report["passingWitnesses"], {"final.read": 1})
        self.assertEqual(report["passedHistories"], 0)
        self.assertEqual([f["continued"] for f in report["failures"]], [True, True])
        audit = reference_report.server_summary([self.plan], report, {})
        self.assertEqual((audit["failed"], audit["steps"]["failed"], audit["steps"]["uncheckedAfterFailure"]),
                         (1, 2, 0))
        for key, value in (("continued", 1), ("continued", False), ("type", "adapter-or-transport"), ("step", 2)):
            bad = deepcopy(report)
            bad["failures"][0][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                reference_report.server_summary([self.plan], bad, {})

    def test_stop_at_transport_or_frame_failure(self):
        for count, replies in ((1, [Violation("invalid checksum")]),
                               (2, [{"ok": 1, "value": 4}, OSError("closed")])):
            report, calls = self.execute(replies)
            self.assertEqual(calls, count)
            self.assertNotIn("continued", report["failures"][-1])
            audit = reference_report.server_summary([self.plan], report, {})
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 3 - count)

    def test_no_dependent_write_or_other_cursor(self):
        for step in (replace(self.query, request={**self.query.request, "pipeline": [{"$out": "other"}]}),
                     replace(self.query, expect=ok(handle=Bind("n", Kind.INT64))),
                     replace(self.query, flags=2), replace(self.query, pending=ok())):
            unsafe = replace(self.plan, steps=(step, self.read))
            self.assertFalse(run.independent_tail(unsafe, 1))
        for cmd in ({"drop": "items"}, {**self.read.request, "$db": "another"}):
            unsafe = replace(self.plan, steps=(self.query, replace(self.read, request=cmd)))
            self.assertFalse(run.independent_tail(unsafe, 1))
        for plan in rotation.histories():
            self.assertEqual(run.independent_tail(plan, len(plan.steps) - 1),
                             "comment" in plan.steps[-2].request)

    def test_premature_removal_is_a_failure_even_if_the_shard_disappears(self):
        plan = owners.drain(paused=True)
        poll, listing, last = [s for s in plan.steps if isinstance(s, owners.PausedDrain)]
        self.assertTrue(run.independent_tail(plan, plan.steps.index(poll) + 1))
        done = {"ok": 1, "state": "completed", "shard": owners.SHARD}
        check(poll.removed, done, {})
        with self.assertRaises(Violation):
            check(poll.expect, done, {})
        with self.assertRaises(ValueError):
            poll.after_removal()
        self.assertEqual(listing.after_removal().expect, owners.routing.listing().expect)
        self.assertIsNone(last.after_removal().pending)
        absent = {"ok": 0, "code": 70, "errmsg": "shard not found"}
        check(last.after_removal().expect, absent, {})
        check(last.expect, done, {})
        for expected, wrong in ((last.expect, absent), (last.after_removal().expect, done),
                                (poll.removed, {**done, "shard": "elsewhere"})):
            with self.assertRaises(Violation):
                check(expected, wrong, {})
