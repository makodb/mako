"""Keep presence evidence independent of the contract and any target data."""

from contextlib import nullcontext, redirect_stdout
from dataclasses import replace
import io
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import reference_report
import contract
import reply_coverage
import reply_observations as observations
import run
import wire
from mongo80 import exchange, fail_points, internal_info, reply_scope
from mongo80.terms import History, IfPresent, Kind, SourceReview, Step, fail, ok


class OptionalReplies(unittest.TestCase):
    def setUp(self):
        self.step = Step(("idxreply.create",), {"create": "items", "$db": "sample"},
                         ok(note=IfPresent(Kind.NONEMPTY)))
        self.plan = History("diagnostic", (self.step,) * 3)
        self.site = {"history": self.plan.name, "step": 1, "command": "create",
                     "path": "note", "parents": 1, "present": 1}

    def execute(self, replies):
        report = dict(run.empty_counts(), histories=1, steps=3, inapplicable=[], additionalReplicaBootstraps=0,
                      deploymentHistories={"standalone": 1}, offlineChecks={"tests": 1})
        server = SimpleNamespace(profile="standalone", port=1)
        with (redirect_stdout(io.StringIO()), patch.object(wire, "connect", return_value=nullcontext()),
              patch.object(wire, "observe", side_effect=replies)):
            run.execute("mongodb", [self.plan], server, report, None)
        return report

    def test_observations_are_counts_only_after_primary_check(self):
        report = self.execute([{"ok": 1, "note": "private"}, {"ok": 1}, {"ok": 1, "note": 7}])
        self.assertEqual(report["passedSteps"], 2)
        self.assertEqual(report["passedHistories"], 0)
        self.assertEqual(report["optionalReplies"], [self.site, {**self.site, "step": 2, "present": 0}])
        summary = reference_report.server_summary([self.plan], report, {})
        self.assertEqual(summary["optionalReplies"], [
            {"source": "command", "command": "create", "path": "note", "checks": 2, "empty": 0,
             "parents": 2, "present": 1}])
        self.assertNotIn("private", str(summary))

    def test_focused_selections_reach_every_conditional_check(self):
        suites = contract._suites()
        all_plans = suites["all"] + [p for s in contract.PRIVATE_SUITES for p in suites[s]]
        expected = {p.name: p for p in all_plans if any(observations.selected(s) for s in p.steps)}
        member, = [p for p in suites["member-discovery"] if p.name == contract.member_discovery.NAME]
        plans = [*suites["reply-conditions"], member]
        self.assertEqual({p.name for p in plans}, set(expected))
        self.assertTrue(all(expected[p.name] is p for p in plans))
        self.assertEqual(sum(len(observations.selected(s)) for p in plans for s in p.steps), 144)
        self.assertEqual([(i, observations.selected(s)) for i, s in enumerate(expected["exchange_types"].steps, 1)
                          if observations.selected(s)],
                         [(11, ("cursors[].cursor.invalidated", "cursors[].cursor.partialResultsReturned",
                                "cursors[].cursor.type"))])
        for label in ("maxSize", "maxObjects"):
            sizes = expected["typed_admin_" + label]
            self.assertEqual([(i, observations.selected(s)) for i, s in enumerate(sizes.steps, 1)
                              if observations.selected(s)],
                             [(i, ("estimate",)) for i in (3, 5, 6)])

    def test_probe_disconnections_remain_steps_without_optional_reply_credit(self):
        rows = [(plan.name, i, step) for plan in fail_points.histories()
                for i, step in enumerate(plan.steps, 1) if type(step) is fail_points.Probe]
        closed = [(name, i, step) for name, i, step in rows if step.dropped]
        self.assertTrue({"insert", "find"} <= {step.command for _, _, step in closed})
        self.assertEqual(observations.summarize([], rows), [])
        name, i, step = closed[0]
        with self.assertRaisesRegex(ValueError, "unplanned optional reply"):
            observations.summarize([{**self.site, **observations.site(name, i, step)}], rows)
        # A normal command with the same malformed envelope is still an error.
        step = next(s for _, _, s in closed if s.command == "find")
        with self.assertRaisesRegex(ValueError, "unclassified command"):
            observations.selected(Step(step.rules, step.request, step.expect))

    def test_all_server_schedules_can_be_classified_before_deployment(self):
        for suite in reference_report.SERVER:
            for plan in run.selected(suite, None):
                for step in plan.steps:
                    observations.selected(step)

    def test_auditor_requires_the_exact_successful_sites(self):
        report = self.execute([{"ok": 1, "note": "private"}, TimeoutError("broken")])
        for edit in ([], [self.site, self.site], [{**self.site, "step": 2}], [{**self.site, "present": True}],
                     [{**self.site, "parents": 2}], [{**self.site, "value": "private"}],
                     [{**self.site, "present": -1}], [{**self.site, "command": "drop"}]):
            with self.assertRaisesRegex(ValueError, "optional reply"):
                reference_report.server_summary([self.plan], {**report, "optionalReplies": edit}, {})

    def test_failed_poll_and_secondary_reading_provide_no_presence_credit(self):
        waiting = ok(note=IfPresent(Kind.NONEMPTY))
        other = replace(self.step, expect=ok(), pending=waiting, review=SourceReview("other.source", waiting))
        for step in (other, replace(self.step, expect=fail(2)), replace(self.step, expect=ok(note=Kind.NONEMPTY))):
            self.assertEqual(observations.selected(step), ())
        step = replace(self.step, expect=ok(done=True, note=IfPresent(Kind.NONEMPTY)), pending=ok(done=False))
        seen = []
        with (patch.object(wire, "observe", side_effect=[{"ok": 1, "done": False, "note": "wait"},
                                                       {"ok": 1, "done": True}]),
              patch("wire.time.sleep")):
            wire.exchange(None, 1, step, {}, checked=lambda v: seen.extend(observations.sample(("note",), v)))
        self.assertEqual(seen, [{"path": "note", "parents": 1, "present": 0}])

    def test_count_each_exchange_consumer_once(self):
        step = exchange.consumers("test", "roundrobin").steps[2]
        paths = observations.selected(step)
        self.assertEqual(len(paths), 3)
        data = {"cursors": [{"cursor": {"type": "results"}}, {"cursor": {"invalidated": False}}]}
        rows = [{**observations.site("exchange", 3, step), **s} for s in observations.sample(paths, data)]
        expected = [("exchange", 3, step)]
        result = observations.summarize(rows, expected)
        self.assertEqual({r["path"]: r["present"] for r in result},
                         {"cursors[].cursor.type": 1, "cursors[].cursor.invalidated": 1,
                          "cursors[].cursor.partialResultsReturned": 0})
        self.assertTrue(all(r["parents"] == 2 for r in result))
        rows[0].update(parents=1)
        with self.assertRaisesRegex(ValueError, "parent"):
            observations.summarize(rows, expected)

    def test_empty_queues_are_not_omitted_conversions(self):
        step = internal_info.locks(held=True)
        data = {"lockInfo": [{"pending": [], "granted": [{"convertMode": "NONE"}, {}]}]}
        rows = [{**observations.site("locks", 1, step), **s}
                for s in observations.sample(observations.selected(step), data)]
        queue = {r["path"].split(".")[1]: r for r in observations.summarize(rows, [("locks", 1, step)])}
        self.assertEqual((queue["pending[]"]["empty"], queue["pending[]"]["parents"]), (1, 0))
        self.assertEqual((queue["granted[]"]["present"], queue["granted[]"]["parents"]), (1, 2))
        with self.assertRaisesRegex(ValueError, "queue"):
            observations.summarize(rows, [("locks", 1, replace(step, rules=(*step.rules, "reply.waiter")))])

    def test_duplicate_or_unreviewed_path_rejected(self):
        case = reply_scope.CASES[0]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            reply_coverage.index([case, case])
        for field in ("condition", "limit", "rule", "status", "source"):
            with self.assertRaisesRegex(ValueError, "invalid reply"):
                reply_coverage.index([replace(case, **{field: ""})])
        mixed, = (r for r in reply_scope.CASES if r.required_at is not None and r.source == "generic")
        local = next(r for r in reply_scope.CASES if r.paths == ("cwwc",))
        with self.assertRaisesRegex(ValueError, "invalid required"):
            reply_coverage.index([replace(local, required_at=("find", "admit.hello"))])
        for override in ({"source": "manual"}, {"status": "forbidden"}, {"required_at": "ab"},
                         {"required_at": ("aggregate", "")}, {"required_at": ("aggregate",)}):
            with self.assertRaisesRegex(ValueError, "invalid required"):
                reply_coverage.index([replace(mixed, **override)])
        entries = {"create": {"fields": [], "release": {"replies": [{"status": "conditional",
                                                                    "path": "another"}]}}}
        with self.assertRaisesRegex(ValueError, "review reply scope"):
            reply_coverage.bind(entries, {}, [], None, complete=False)
        entries["create"]["release"]["replies"][0]["path"] = "note"
        with self.assertRaisesRegex(ValueError, "witness"):
            reply_coverage.bind(entries, {"create": []}, [], None, complete=False)
