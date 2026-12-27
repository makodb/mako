import unittest

import contract
from mongo80.diagnostics import diagnostic
from mongo80.fields import compatible
from mongo80.profiling import OTHER, Profiler, controls, histories
from mongo80.terms import Long, Unsupported, Violation, check
import run


class ProfilingTests(unittest.TestCase):
    def test_return_previous_and_do_not_share_level_or_filter(self):
        plan = controls()
        previous = {"ok": 1, "was": 0, "slowms": 321, "sampleRate": 0.25}
        check(plan.steps[1].expect, previous, {})
        for other in ({"was": 1}, {"slowms": 100}, {"sampleRate": 0}, {"filter": {"op": "query"}}):
            with self.assertRaises(Violation):
                check(plan.steps[1].expect, {**previous, **other}, {})
        prior = {**previous, "was": 1, "slowms": 500, "sampleRate": 0, "note": "filter replaces slowms and sampleRate"}
        for field in ("query", {"$eq": "query"}):
            check(plan.steps[3].expect, {**prior, "filter": {"op": field}}, {})
        for other in (prior, {**prior, "filter": {"op": "insert"}}):
            with self.assertRaises(Violation):
                check(plan.steps[3].expect, other, {})
        check(plan.steps[4].expect, {"ok": 1, "was": 1, "slowms": 500, "sampleRate": 0}, {})

    def test_profile_record_is_deterministic_only_for_selected_parameters(self):
        p = Profiler("test")
        self.assertFalse(p.captures("query"))
        p.configure(1)
        with self.assertRaises(Unsupported):
            p.captures("query")
        p.configure(1, filter={"op": "query"}, sampleRate=0.0)
        p.configure(0, db=OTHER)
        self.assertTrue(p.captures("query"))
        self.assertFalse(p.captures("insert"))
        p.configure(2)
        self.assertTrue(p.captures("insert"))
        self.assertTrue(p.captures("query"))

    def test_capture_and_omission_are_observed_through_the_profile_collection(self):
        plans = {p.name: p for p in histories()}
        for case in ("included", "excluded", "unsampled", "all"):
            p = plans["profile_" + case]
            expected = p.steps[-1].expect
            self.assertEqual(p.steps[-1].request["find"], "system.profile")
            row = {"ns": "profile_work.samples", "op": "query"}

            def response(count):
                return {"ok": 1, "cursor": {"id": Long(0), "ns": "profile_work.system.profile",
                                            "firstBatch": [row] * count}}

            count = int(case in ("included", "all"))
            check(expected, response(count), {})
            for wrong in (1 - count, 2):
                with self.assertRaises(Violation):
                    check(expected, response(wrong), {})

    def test_field_table_has_a_literal_sentinel_and_a_double_rate(self):
        info = contract.coverage(command="profile")["profile"]
        fields = {f["path"]: f for f in info["fields"]}
        self.assertTrue(all(f["status"] == "witnessed" for f in fields.values()))
        field = fields["filter"]
        self.assertEqual(field["typeRule"], "profile.unset")
        for value in ("unset", {"op": "insert"}):
            self.assertTrue(compatible(field["effectiveType"], value))
        self.assertFalse(compatible(field["effectiveType"], "clear"))
        self.assertFalse(compatible("double", 1))
        self.assertTrue(compatible("double", 0.25))

    def test_bad_sampling_and_level_cannot_change_prior_state(self):
        plan = next(p for p in histories() if p.name == "profile_invalid")
        for step in plan.steps[1::2]:
            check(step.expect, {"ok": 0, "code": 2}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        level = plan.steps[-2]
        self.assertEqual(level.review.rule, "profile.level")
        same = {"ok": 1, "was": 0, "slowms": 100, "sampleRate": 1}
        check(level.expect, same, {})
        with self.assertRaises(Violation):
            check(level.review.expect, same, {})
        with self.assertRaises(Violation):
            check(level.expect, {**same, "was": 3}, {})
        for step in plan.steps[::2]:
            check(step.expect, {"ok": 1, "was": 0, "slowms": 100, "sampleRate": 1}, {})

    def test_query_checks_the_effect_of_level_and_invalid_null_filter(self):
        history = next(p for p in histories() if p.name == "profile_inspection")
        before, edit, middle, reject, after = history.steps[2:7]
        self.assertEqual(before.request["profile"], -1)
        self.assertEqual(before, middle)
        self.assertEqual(before, after)
        changed = {"ok": 1, "was": 1, "slowms": 325, "sampleRate": 0.25,
                   "filter": {"op": "query"}, "note": "filter replaces slowms and sampleRate"}
        check(edit.expect, changed, {})
        check(after.expect, changed, {})
        check(reject.expect, {"ok": 0}, {})
        for pattern in (edit.expect, after.expect):
            with self.assertRaises(Violation):
                check(pattern, {**changed, "was": 3}, {})
        with self.assertRaises(Violation):
            check(reject.expect, changed, {})

    def test_profiling_writes_never_share_a_process_between_histories(self):
        plans = contract.compile_plans("profiling")
        self.assertEqual(len(plans), 13)
        self.assertTrue(all(any(step.command == "profile" for step in p.steps) for p in plans))
        self.assertEqual(list(run.deployments(plans)), [("standalone", [p]) for p in plans])

    def test_pool_diagnostics_reject_negative_counts_without_assuming_equal_totals(self):
        reply = {"ok": 1, "totalCreated": 7, "totalLeased": 1, "totalAvailable": 0, "totalRefreshing": 0,
                 "totalInUse": 3, "hosts": {}, "pools": {}}
        required = diagnostic({"connPoolStats": 1}).expect
        check(required, reply, {})
        for wrong in ({"totalAvailable": -1}, {"totalCreated": True}, {"hosts": []}):
            with self.assertRaises(Violation):
                check(required, {**reply, **wrong}, {})

    def test_full_annotation_check_remains_mandatory_alongside_storage_projection(self):
        plans = {h.name: h for h in histories()}
        for suffix in ("included", "excluded", "unsampled", "all"):
            full = plans["profile_" + suffix]
            records = plans[full.name + "_records"]
            self.assertEqual([s.request for s in full.steps], [s.request for s in records.steps])
            self.assertEqual(full.steps[-1], records.steps[-1])
            for step, projected in zip(full.steps, records.steps):
                if step.command == "profile":
                    self.assertIn("profile.activate", projected.rules)
                    self.assertNotIn("profile.note", projected.rules)
                    self.assertIsNone(projected.review)
                else:
                    self.assertEqual(step, projected)
        initial = plans["profile_included"].steps[0]
        self.assertEqual(initial.review.rule, "profile.note")
        old = {"ok": 1, "was": 0, "slowms": 100, "sampleRate": 1}
        with_note = {**old, "note": "filter replaces slowms and sampleRate"}
        check(initial.review.expect, old, {})
        check(initial.expect, with_note, {})
        with self.assertRaises(Violation):
            check(initial.review.expect, with_note, {})
        with self.assertRaises(Violation):
            check(initial.expect, old, {})
        with self.assertRaises(Violation):
            check(initial.expect, {**with_note, "filter": {"op": "query"}}, {})
        with self.assertRaises(Violation):
            check(initial.expect, {"ok": 1, "was": 0, "slowms": 100, "sampleRate": 1, "note": "new"}, {})
