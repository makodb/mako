from contextlib import redirect_stdout
from dataclasses import replace
import io
import unittest
from unittest.mock import MagicMock, Mock, patch

import contract
import reference_report
import run
import wire

from mongo80 import resharding_fields as layout
from mongo80.terms import Binary, Long, Timestamp, Violation, check


class ReshardingFields(unittest.TestCase):
    def test_ready_requires_one_positive_timestamp_and_the_same_namespace(self):
        plan = layout.submit("clone")
        step = next(s for s in plan.steps if "layout.clone" in s.rules)
        pos = plan.steps.index(step)
        commit, started = plan.steps[pos+1:pos+3]
        self.assertEqual(started.start_before, 4)
        self.assertEqual(started.request["reshardingUUID"], layout.CLONE_ID)
        self.assertNotEqual(layout.CLONE_ID, layout.sessions.UNUSED)
        self.assertEqual(plan.steps[pos-1].command, "insert")
        name = commit.request["commitReshardCollection"]
        self.assertEqual(name, started.request["reshardCollection"])
        self.assertEqual(step.request["filter"], {"ns": name, "cloneTimestamp": {"$exists": True}})
        row = {"ns": name, "cloneTimestamp": Timestamp(1)}

        def result(*batch, ns="config.reshardingOperations", cursor=Long(0)):
            return {"ok": 1, "cursor": {"ns": ns, "id": cursor, "firstBatch": list(batch)}}

        check(step.expect, result(row), {})
        check(step.pending, result(), {})
        for bad in (result(row, row), result(row, ns=name), result(cursor=Long(1)), result(ns=name),
                    result({"ns": name}), result({**row, "ns": "other"}),
                    *(result({**row, "cloneTimestamp": v}) for v in (None, Timestamp(0), Long(1)))):
            for predicate in (step.expect, step.pending):
                with self.assertRaises(Violation):
                    check(predicate, bad, {})
        with patch.object(wire, "observe", side_effect=(result(), result(row))) as observed:
            wire.exchange(None, 1, step, {})
        self.assertEqual(observed.call_count, 2)
        with self.assertRaises(Violation):
            check(step.expect, result(), {})
        with self.assertRaises(Violation):
            check(step.pending, result(row), {})

    def test_only_an_exact_registered_replacement_can_continue(self):
        for plan in (*layout.active(), layout.submit("preset")):
            index = next(i for i, s in enumerate(plan.steps, 1) if s.command == "commitReshardCollection")
            self.assertEqual([i for i in range(1, len(plan.steps)) if layout.issued(plan, i)], [index])
            self.assertTrue(run.independent_tail(plan, index))
            for pos in (index - 1, index):
                empty = list(plan.steps)
                empty[pos] = replace(empty[pos], request={})
                self.assertFalse(run.independent_tail(replace(plan, steps=tuple(empty)), index))
            steps = list(plan.steps)
            steps[index] = replace(steps[index], start_before=1)
            self.assertFalse(layout.issued(replace(plan, steps=tuple(steps)), index))
        plan = layout.submit("clone")
        for edit in ({"pending": None}, {"request": {"find": "wrong", "$db": "config"}}):
            bad = replace(plan, steps=tuple(replace(s, **edit) if "layout.clone" in s.rules else s
                                            for s in plan.steps))
            with self.assertRaisesRegex(ValueError, "private resharding"):
                contract.validate([bad], contract.rulebook())

    def execute(self, plan, reply, completed):
        n = len(plan.steps)
        setup = layout.routing.bootstrap()
        report = dict(run.empty_counts(), histories=2, steps=n+len(setup.steps), inapplicable=[],
                      additionalReplicaBootstraps=0, deploymentHistories={plan.profile: 2}, offlineChecks={"tests": 1})
        profile = Mock(profile=plan.profile, router_port=24001, port=24000)
        with (redirect_stdout(io.StringIO()), patch.object(wire, "connect", side_effect=lambda _: MagicMock()),
              patch.object(wire, "exchange"), patch.object(wire, "dispatch") as sent,
              patch.object(wire, "observe", side_effect=[reply]),
              patch.object(wire, "completion", side_effect=[completed]) as final):
            run.execute("memory", [setup, plan], profile, report, None)
        sent.assert_called_once()
        if final.called:
            final.assert_called_once_with(*sent.call_args.args[:3])
        return report, final.called

    def test_observe_each_pending_reply_after_a_confirmed_missing_coordinator(self):
        from mongo80 import admission, redistribution
        missing = {"ok": 0, "code": 339, "errmsg": "no such resharding operation"}
        aborted = {"ok": 0, "code": 341, "errmsg": "cancelled"}
        schedules = (*redistribution.schedules(), *redistribution.cloned(), *admission.campaigns()[:2])
        for h in schedules:
            index, = [i for i in range(1, len(h.steps)) if run.issued_resharding(h, i)]
            self.assertTrue(run.independent_tail(h, index))
            decision, pending = h.steps[index - 1:index + 1]
            self.assertGreater(pending.start_before, 1)
            self.assertEqual(pending.command, "reshardCollection")
            commit = decision.command == "commitReshardCollection"
            key, other = ("commitCode", "abortCode") if commit else ("abortCode", "commitCode")
            plans = [layout.routing.bootstrap(), h]
            report, read = self.execute(h, missing, {"ok": 1} if commit else aborted)
            self.assertTrue(read)
            summary = reference_report.server_summary(plans, report, {})
            f, = summary["failures"]
            self.assertEqual((f["step"], f["command"], f[key]), (index, decision.command, 339))
            self.assertTrue(f["continued"])
            self.assertNotIn(other, f)
            self.assertEqual(summary["steps"]["passed"], report["steps"] - 1)
            self.assertEqual(summary["steps"]["uncheckedAfterFailure"], 0)
            self.assertEqual(summary["passed"], 1)
            bad = {**report["failures"][0], other: 339}
            with self.assertRaisesRegex(ValueError, "missing-coordinator"):
                reference_report.server_summary(plans, {**report, "failures": [bad]}, {})
            # If the original reply fails there is no basis for checking
            # the assumed collection state or for replaying either command.
            report, read = self.execute(h, missing, aborted if commit else {"ok": 1})
            self.assertTrue(read)
            summary = reference_report.server_summary(plans, report, {})
            self.assertEqual(summary["steps"]["failed"], 2)
            self.assertEqual(summary["steps"]["uncheckedAfterFailure"], len(h.steps) - index - 1)
            report, read = self.execute(h, {**missing, "code": 72}, {"ok": 1})
            self.assertFalse(read)
            self.assertNotIn(key, report["failures"][0])
            for step in (decision, pending):
                modified = replace(step, request={**step.request, step.command: "other.collection"})
                altered = replace(h, steps=tuple(modified if s is step else s for s in h.steps))
                self.assertFalse(run.issued_resharding(altered, index))
                self.assertFalse(run.independent_tail(altered, index))

    def test_missing_coordinator_cannot_pass_or_mask_a_failed_replacement(self):
        plan = layout.submit("clone")
        plans = [layout.routing.bootstrap(), plan]
        missing = {"ok": 0, "errmsg": "missing", "code": 339}
        report, read = self.execute(plan, missing, {"ok": 1})
        self.assertTrue(read)
        summary = reference_report.server_summary(plans, report, {})
        failure, = summary["failures"]
        self.assertEqual(failure["commitCode"], 339)
        self.assertTrue(failure["continued"])
        self.assertEqual(summary["steps"]["passed"], report["steps"]-1)
        self.assertNotIn("reshape.commit", report["passingWitnesses"])
        self.assertEqual(summary["passed"], 1)
        for value in (None, "339", 339.0, 9):
            bad = dict(report["failures"][0], commitCode=value)
            if value is None:
                del bad["commitCode"]
            with self.assertRaisesRegex(ValueError, "missing-coordinator"):
                reference_report.server_summary(plans, {**report, "failures": [bad]}, {})
        for failed in ({"ok": 0}, TimeoutError()):
            report, read = self.execute(plan, missing, failed)
            self.assertTrue(read)
            summary = reference_report.server_summary(plans, report, {})
            self.assertEqual(summary["steps"]["failed"], 2)
            self.assertEqual(summary["steps"]["uncheckedAfterFailure"], len(plan.steps)-failure["step"]-1)
        for other in ({"ok": 0, "code": 339}, {**missing, "code": 9}, TimeoutError()):
            report, read = self.execute(plan, other, {"ok": 1})
            self.assertFalse(read)
            self.assertNotIn("continued", report["failures"][0])

    def test_preset_is_effective_only_on_its_own_cluster(self):
        setup, plan = layout.controlled()
        profile = layout.replica.PRESET
        self.assertEqual([p.profile for p in (setup, plan)], [profile, profile])
        self.assertEqual(run.selected(layout.CONTROL, plan.name), [setup, plan])
        self.assertEqual(list(run.deployments([setup, plan])), [(profile, [setup, plan])])
        operation, = [s for s in plan.steps if "layout.control" in s.rules]
        self.assertNotIn("numInitialChunks", operation.request)
        self.assertEqual(operation.request["_presetReshardedChunks"], [layout.PRESET])
        other = replace(operation, request={**operation.request, "numInitialChunks": 1})
        for bad in (replace(plan, profile=layout.replica.ROUTER),
                    replace(plan, steps=tuple(other if s is operation else s for s in plan.steps))):
            with self.assertRaisesRegex(ValueError, "preset resharding"):
                contract.validate([bad], contract.rulebook())
        default, = [p for p in layout.histories() if any("layout.disabled" in s.rules for s in p.steps)]
        refused, = [s for s in default.steps if "layout.disabled" in s.rules]
        self.assertEqual(default.profile, layout.replica.ROUTER)
        self.assertNotIn("numInitialChunks", refused.request)
        with self.assertRaises(Violation):
            check(refused.expect, {"ok": 1}, {})

    def test_source_and_replacement_are_distinct_across_both_retries(self):
        plan = layout.submit("interval")
        started, = [s for s in plan.steps if "layout.replace" in s.rules]
        self.assertEqual(started.start_before, 3)
        self.assertEqual(started.request["collectionUUID"], layout.guard.CURRENT)
        original = Binary(b"x" * 16, 4)
        env = {layout.guard.CURRENT.name: original}
        replacement = Binary(b"y" * 16, 4)
        pos = plan.steps.index(started)

        def observe(step, identity):
            fields = step.expect.fields["cursor"].fields
            item = {"name": fields["firstBatch"][0].fields["name"], "info": {"uuid": identity}}
            check(step.expect, {"ok": 1, "cursor": {**fields, "firstBatch": [item]}}, env)

        with self.assertRaises(Violation):
            observe(plan.steps[pos+1], original)
        observe(plan.steps[pos+1], replacement)
        for i in (pos+2, pos+4):
            retry = plan.steps[i].request
            self.assertNotIn("collectionUUID", retry)
            self.assertEqual(retry["reshardingUUID"], started.request["reshardingUUID"])
            with self.assertRaises(Violation):
                observe(plan.steps[i+1], original)
            observe(plan.steps[i+1], replacement)

    def test_preset_rejection_and_complete_explicit_distribution_are_separate(self):
        for label, opts, code in layout.invalid():
            if label == "preset":
                self.assertEqual(code, 2)
                self.assertEqual(opts["_presetReshardedChunks"], [layout.PRESET])
        for plan in layout.active():
            self.assertFalse(any("_presetReshardedChunks" in s.request for s in plan.steps))
            chunk, = [s for s in plan.steps if s.request.get("find") == "chunks"]
            self.assertEqual(chunk.request["filter"], {"uuid": layout.NEXT})
