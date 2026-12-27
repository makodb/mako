"""A failed predicate never earns credit from an independent follow-up."""

from contextlib import nullcontext, redirect_stdout
from copy import deepcopy
from dataclasses import replace
import io
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import failpoint_target
import reference_report
import run
import wire
from mongo80 import fail_points, maintenance, numeric_fold_cases, owners, rotation, shard_transactions
from mongo80 import stable_client, sync_chaining, voters
from mongo80.terms import Bind, History, Kind, Long, SourceReview, Step, Violation, check, ok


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

    def test_removable_sum_public_verdict_and_readback_survive_a_failed_tag(self):
        self.plan = next(p for p in numeric_fold_cases.histories() if p.name.endswith("fold_lower"))
        _, query, read = self.plan.steps
        rows = query.review.expect.fields["cursor"].fields["firstBatch"]
        source = read.expect.fields["cursor"].fields["firstBatch"]
        ns = read.expect.fields["cursor"].fields["ns"]
        for actual, matched in ((rows, True), ([], False)):
            report, count = self.execute([{"ok": 1, "n": 3},
                                          {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": actual}},
                                          {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": source}}])
            self.assertEqual(count, 3)
            self.assertEqual(report["passedSteps"], 2)
            self.assertEqual(report["passedHistories"], 0)
            self.assertNotIn("window.removable_size", report["passingWitnesses"])
            comparison, = report["sourceReviews"]
            self.assertIs(comparison["matched"], matched)
            report.update(sourceReviews=[], publishedChecks=[{**comparison, "against": "window.removable_size"}])
            rules = {"window.promoted_size": {"publishedAgainst": "window.removable_size"}}
            audit = reference_report.server_summary([self.plan], report, rules)
            self.assertEqual(audit["steps"]["failed"], 1)
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 0)
            with self.assertRaisesRegex(ValueError, "publishedChecks"):
                reference_report.server_summary([self.plan], {**report, "publishedChecks": []}, rules)
        report, count = self.execute([{"ok": 1, "n": 3}, TimeoutError("dropped")])
        self.assertEqual(count, 2)
        self.assertEqual(report["sourceReviews"], [])

    def test_already_decoded_driver_batches_keep_only_independent_checks(self):
        fold = next(p for p in stable_client.ordinary(numeric_fold_cases.clients()) if p.name.endswith("fold_lower"))
        control = next(p for p in stable_client.ordinary(maintenance.clients()) if p.name == "driver-maintenance_auto")
        for plan, failed in ((fold, {2}), (control, {7, 8, 9})):
            observed = [{} for _ in plan.steps]
            if plan is fold:
                observed[1] = {"rows": fold.steps[1].review.expect.fields["rows"]}
            else:
                event = {"name": "autoCompact", "database": "admin", "command": plan.steps[7].request["command"]}
                observed[7] = {"events": [event], "success": False, "error": "busy",
                               "reply": {"ok": 0, "code": 314, "errmsg": "busy"}}
                observed[8] = dict(observed[7], events=[])
            reports = run.empty_counts()
            seen = []

            def verify(p, i, step, actual, env, report, passed):
                seen.append(i)
                if i in failed:
                    raise Violation("failed response")
                passed.update(step.rules)

            server = SimpleNamespace(profile="standalone", port=1)
            with redirect_stdout(io.StringIO()), patch.object(run.driver, "observe", return_value=observed), \
                    patch.object(run, "check_public_result", side_effect=verify):
                run.execute("mongodb", [plan], server, reports, None)
            self.assertEqual(seen, list(range(1, len(plan.steps) + 1)))
            self.assertEqual({f["step"] for f in reports["failures"] if f["continued"]}, failed)
            if plan is control:
                self.assertEqual([f["compactionBusy"] for f in reports["failures"]], [False, True, False])
            else:
                self.assertNotIn("compactionBusy", reports["failures"][0])
            self.assertEqual(reports["passedSteps"], len(plan.steps) - len(failed))
            self.assertEqual(reports["passedHistories"], 0)
            self.assertEqual([r["matched"] for r in reports["sourceReviews"]], [True] if plan is fold else [])
            self.assertFalse(run.independent_tail(plan, 1))
            tail = replace(plan.steps[-1], request={"api": "unexpected"})
            self.assertFalse(run.independent_tail(replace(plan, steps=(*plan.steps[:-1], tail)), min(failed)))

    def timed(self, ns, *, wrong_reply=False):
        plan, = [p for p in fail_points.histories() if p.name == "failpoint_delay"]
        server = SimpleNamespace(profile=plan.profile, port=27017)
        report = dict(run.empty_counts(), inapplicable=[], histories=1, steps=7, additionalReplicaBootstraps=0,
                      deploymentHistories={plan.profile: 1}, offlineChecks={"tests": 1})
        # The timed ping leaves the worker lane just before the wait request on the control lane.
        ticks = [0, 1, 10, 11, 12, 500_000_010, 600_000_000, 610_000_000,
                 700_000_000, 700_000_000 + ns, 900_000_000, 910_000_000, 920_000_000, 930_000_000]
        replies = [{"ok": 1, "count": 0}, {"ok": 1}, {"ok": 1}, {"ok": 1, "count": 1},
                   {"ok": 0, "code": 2 if wrong_reply else 91, "errmsg": "fault", "errorLabels": [fail_points.LABEL]},
                   {"ok": 1, "count": 2},
                   {"ok": 1, "cursor": {"ns": "failpoint_observer.items", "id": Long(0), "firstBatch": []}}]
        with (redirect_stdout(io.StringIO()), patch.object(wire, "connect", return_value=nullcontext()),
              patch.object(wire, "completion", side_effect=replies), patch.object(wire, "dispatch") as sent,
              patch.object(failpoint_target.time, "monotonic_ns", side_effect=ticks),
              patch.object(failpoint_target.select, "select", return_value=([], [], []))):
            run.execute("mongodb", [plan], server, report, None)
        return plan, report, sent.call_count

    def test_timing_failure_cannot_hide_cleanup_and_readback(self):
        plan, report, calls = self.timed(79_999_999)
        self.assertEqual((calls, report["passedSteps"], report["passedHistories"]), (7, 6, 0))
        self.assertEqual(report["passingWitnesses"]["failpoint.block"], 1)
        self.assertEqual(report["passingWitnesses"]["failpoint.readback"], 1)
        audit = reference_report.server_summary([plan], report, {})
        self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 0)
        self.assertEqual(audit["failures"][0]["elapsedNS"], 79_999_999)
        for value in (False, -1, 80_000_000, None):
            bad = deepcopy(report)
            if value is None:
                del bad["failures"][0]["elapsedNS"]
            else:
                bad["failures"][0]["elapsedNS"] = value
            with self.assertRaisesRegex(ValueError, "measured continuation"):
                reference_report.server_summary([plan], bad, {})
        _, report, _ = self.timed(80_000_000)
        self.assertEqual(report["passedHistories"], 1)

    def test_incorrect_injected_error_never_counts_as_an_early_reply(self):
        _, report, calls = self.timed(79_000_000, wrong_reply=True)
        self.assertEqual(calls, 5)
        self.assertNotIn("continued", report["failures"][0])
        self.assertNotIn("elapsedNS", report["failures"][0])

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

    def test_decoded_final_comparison_is_distinct_from_a_continuation(self):
        last = replace(self.read, review=SourceReview("final.extra", ok(n=2)))
        self.plan = replace(self.plan, steps=(self.query, self.query, last))
        self.assertFalse(run.independent_tail(self.plan, 3))
        registry = {"final.extra": {}}
        for actual in (2, 3):
            report, count = self.execute([{"ok": 1, "value": 2}] * 2 + [{"ok": 1, "n": actual}])
            self.assertEqual(count, 3)
            failure, = report["failures"]
            self.assertNotIn("continued", failure)
            self.assertTrue(failure["terminalReview"])
            summary = reference_report.server_summary([self.plan], report, registry)
            self.assertEqual(summary["steps"]["passed"], 2)
            self.assertEqual(summary["steps"]["failed"], 1)
            self.assertEqual(summary["sourceReviews"][0]["matched"], actual == 2)
            self.assertEqual(report["passingWitnesses"], {"aggregate.read": 2})
            for changes in ({"step": 2}, {"type": "adapter-or-transport"}, {"continued": True},
                            {"terminalReview": 1}):
                bad = {**report, "failures": [{**failure, **changes}]}
                with self.assertRaises(ValueError):
                    reference_report.server_summary([self.plan], bad, registry)
            with self.assertRaises(ValueError):
                reference_report.server_summary([self.plan], {**report, "sourceReviews": []}, registry)
        for error in (Violation("bad frame"), OSError("disconnected"), wire.ReplyMismatch("no comparison")):
            report, count = self.execute([{"ok": 1, "value": 2}] * 2 + [error])
            self.assertEqual(count, 3)
            self.assertFalse(report["sourceReviews"])
            self.assertNotIn("terminalReview", report["failures"][0])
            reference_report.server_summary([self.plan], report, registry)

    def test_stop_at_transport_or_frame_failure(self):
        for count, replies in ((1, [Violation("invalid checksum")]),
                               (2, [{"ok": 1, "value": 4}, OSError("closed")])):
            report, calls = self.execute(replies)
            self.assertEqual(calls, count)
            self.assertNotIn("continued", report["failures"][-1])
            audit = reference_report.server_summary([self.plan], report, {})
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 3 - count)

    def ordered(self, setup, plan, bad, exception):
        # Exercise the actual runner and auditor with a failing step on a
        # precompiled schedule. No session or endpoint comes from a failure.
        server = SimpleNamespace(profile=plan.profile, port=1, router_port=2, data_port=3,
                                 reopen=lambda: None, bindings=dict, verify_window=lambda step: None,
                                 transition=lambda step: None,
                                 select=lambda step, env: 1 if step.via == "primary" else 2)
        report = dict(run.empty_counts(), inapplicable=[], histories=2, steps=len(setup.steps) + len(plan.steps),
                      additionalReplicaBootstraps=0, deploymentHistories={plan.profile: 2}, offlineChecks={"tests": 1})
        calls = []

        def exchange(port, index, step, env):
            calls.append((port, index, step.command))
            if step is plan.steps[0]:
                env.update({name: object() for s in plan.steps for name in s.preserve})
            if index == bad and step is plan.steps[bad - 1]:
                raise exception

        with (redirect_stdout(io.StringIO()), patch.object(wire, "connect", side_effect=nullcontext),
              patch.object(wire, "exchange", side_effect=exchange)):
            run.execute("mongodb", [setup, plan], server, report, None)
        self.assertEqual(report["passedHistories"], 1)
        failure, = report["failures"]
        self.assertEqual(failure["step"], bad)
        audit = reference_report.server_summary([setup, plan], report, {})
        self.assertEqual(audit["steps"]["failed"], 1)
        self.assertEqual(audit["passed"], 1)
        return report, audit, calls[len(setup.steps):]

    def test_commit_retry_counter_failure_keeps_both_participant_reads(self):
        for plan in shard_transactions.recovery():
            samples = [n for n, s in enumerate(plan.steps, 1) if "route.recovered_count" in s.rules]
            if not samples:
                continue
            before, after = samples
            self.assertFalse(run.independent_tail(plan, before))
            self.assertFalse(run.independent_tail(plan, after - 1))
            self.assertTrue(run.independent_tail(plan, after))
            report, audit, calls = self.ordered(owners.bootstrap(), plan, after, wire.ReplyMismatch("counter"))
            self.assertTrue(report["failures"][0]["continued"])
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 0)
            self.assertEqual([command for _, _, command in calls[after:]], ["find"] * 6 + ["endSessions"])
            # Reject a changed tail even when the history name and step still match.
            changed = (*plan.steps[:after], replace(plan.steps[after], request={"drop": "other"}),
                       *plan.steps[after + 1:])
            self.assertFalse(run.independent_tail(replace(plan, steps=changed), after))

    def test_incomplete_counter_sample_or_socket_failure_blocks_the_tail(self):
        plan = next(p for p in shard_transactions.recovery() if "commit_restart" in p.name)
        before, after = [n for n, s in enumerate(plan.steps, 1) if "route.recovered_count" in s.rules]
        for n, error in ((before, wire.ReplyMismatch("baseline")), (after, TimeoutError("socket")),
                         (after, Violation("malformed frame"))):
            report, audit, calls = self.ordered(owners.bootstrap(), plan, n, error)
            self.assertNotIn("continued", report["failures"][0])
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], len(plan.steps) - n)
            self.assertEqual(len(calls), n)

    def test_timed_out_secondary_keeps_independent_primary_observation(self):
        setup, plan = voters.bootstrap(), voters.sync_primary()
        failure = wire.SyncSourceTimeout(30.25, 12, "other secondary")
        report, audit, calls = self.ordered(setup, plan, 12, failure)
        self.assertEqual(calls[-2:], [(2, 12, "replSetGetStatus"), (1, 13, "replSetGetStatus")])
        self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 0)
        self.assertEqual(audit["failures"][0]["syncSourceWindow"],
                         {"elapsedMS": 30250, "polls": 12, "last": "other secondary"})
        for delta in ({"elapsedMS": 29999}, {"polls": True}, {"last": "primary"}, {"address": "private"}):
            bad = deepcopy(report)
            bad["failures"][0]["syncSourceWindow"].update(delta)
            with self.assertRaisesRegex(ValueError, "sync source window"):
                reference_report.server_summary([setup, plan], bad, {})
        for kind in ("violation", "adapter-or-transport"):
            bad = deepcopy(report)
            bad["failures"][0]["type"] = kind
            del bad["failures"][0]["syncSourceWindow"]
            with self.assertRaisesRegex(ValueError, "unverified continuation"):
                reference_report.server_summary([setup, plan], bad, {})

    def test_only_a_complete_disabled_status_has_an_independent_recheck(self):
        setup, plan = voters.bootstrap(), sync_chaining.disabled()
        sample = len(plan.steps) - 5
        self.assertTrue(run.independent_tail(plan, sample, chaining=True))
        self.assertFalse(run.independent_tail(plan, sample))
        self.assertFalse(run.independent_tail(plan, sample, sync_timeout=True))
        self.assertFalse(run.independent_tail(plan, sample + 1, chaining=True))
        changed = replace(plan, steps=(*plan.steps[:-1], plan.steps[-6]))
        self.assertFalse(run.independent_tail(changed, sample, chaining=True))
        for observed in ("requested secondary", "no source"):
            report, audit, calls = self.ordered(setup, plan, sample, wire.ChainingMismatch(observed))
            self.assertEqual(audit["failures"][0]["observedSource"], observed)
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 0)
            self.assertEqual([command for _, _, command in calls[sample:]],
                             ["replSetGetConfig", "getParameter", "insert", "find", "replSetGetStatus"])
            for delta in ({"type": "violation"}, {"observedSource": "primary"}, {"step": sample + 1},
                          {"continued": False}):
                bad = deepcopy(report)
                bad["failures"][0].update(delta)
                with self.assertRaises(ValueError):
                    reference_report.server_summary([setup, plan], bad, {})
        for error in (wire.ReplyMismatch("incoherent"), TimeoutError("socket")):
            report, audit, _ = self.ordered(setup, plan, sample, error)
            self.assertNotIn("continued", report["failures"][0])
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], 5)

    def test_disabled_recheck_has_a_bounded_independent_window(self):
        setup, plan = voters.bootstrap(), sync_chaining.disabled()
        error = wire.SyncSourceTimeout(31, 8, "other secondary")
        report, audit, _ = self.ordered(setup, plan, len(plan.steps), error)
        self.assertNotIn("continued", report["failures"][0])
        self.assertEqual(audit["failures"][0]["syncSourceWindow"], error.window)
        self.assertFalse(run.sync_observation(plan, len(plan.steps) - 5))

    def test_first_secondary_timeout_or_unknown_response_stops(self):
        setup, plan = voters.bootstrap(), voters.sync_primary()
        for n, error in ((9, wire.SyncSourceTimeout(31, 2, "none")), (12, TimeoutError("socket")),
                         (12, Violation("inconsistent status")), (12, wire.ReplyMismatch("wrong response"))):
            report, audit, calls = self.ordered(setup, plan, n, error)
            self.assertNotIn("continued", report["failures"][0])
            self.assertEqual(audit["steps"]["uncheckedAfterFailure"], len(plan.steps) - n)
            self.assertEqual(len(calls), n)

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
