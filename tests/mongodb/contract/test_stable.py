from dataclasses import replace
from unittest.mock import Mock
import unittest

import contract
import sources
import wire
from mongo80.stable import STRICT, Versioned, classify
from mongo80.stable_client import api_fields
from mongo80.terms import SourceReview, Violation, check
from test_wire import response


class StableTests(unittest.TestCase):
    def test_explicit_false_is_distinct_from_absent(self):
        off = api_fields({"version": "1", "strict": False})
        default = api_fields({"version": "1"})
        undeclared = api_fields(None)
        check(off, {"apiVersion": "1", "apiStrict": False}, {})
        for expected, bad in ((off, {"apiVersion": "1"}), (undeclared, {"apiVersion": "1"}),
                              (default, {"apiVersion": "1", "apiStrict": False})):
            with self.assertRaises(Violation):
                check(expected, bad, {})

    def test_second_configuration_preserves_first(self):
        plans = contract.compile_plans("client")
        setup, repeated, *calls = next(p.steps for p in plans if p.name == "driver-api_1")
        self.assertTrue(setup.expect.fields["success"])
        self.assertFalse(repeated.expect.fields["success"])
        events = [e for s in calls for e in s.expect.fields["events"]]
        self.assertIn("getMore", [e["name"] for e in events])
        for event in events:
            cmd = event["command"]
            self.assertIs(cmd.fields["apiStrict"], True)
            self.assertIn("apiDeprecationErrors", cmd.absent)

    def test_rejected_write_leaves_data_unchanged(self):
        versioned = Versioned("scope", sources.rows("stable"))
        insert = {"insert": versioned.collection, "documents": [{"_id": 1}]}
        for params in ({"apiStrict": True}, {"apiDeprecationErrors": True}, {"apiVersion": "99"}):
            versioned.issue(insert, params)
            self.assertFalse(versioned.model.state.data)
        versioned.issue(insert, STRICT)
        self.assertIn(1, versioned.model.state.data)

    def test_command_and_stage_exclusions(self):
        allowed = {"aggregate", "find"}
        blocked = {"$listLocalSessions"}
        self.assertEqual(classify({"distinct": "c"}, STRICT, allowed, blocked), "api.strict")
        self.assertEqual(classify({"aggregate": 1, "pipeline": [{"$listLocalSessions": {}}]},
                                  STRICT, allowed, blocked), "api.strict")
        self.assertIsNone(classify({"distinct": "c"}, {"apiVersion": "1"}, allowed, blocked))

    def test_review_never_supersedes_failure(self):
        step = next(s for h in contract.compile_plans("stable") for s in h.steps if s.review)
        self.assertIn("api.missing", step.rules)
        self.assertEqual(step.review.rule, "api.required")
        expected = {"ok": 0, "code": 72, "codeName": "InvalidOptions", "errmsg": "refused"}
        for result in (expected, {**expected, "code": 1}):
            msg = response(result)
            connection = Mock()
            connection.recv.side_effect = [msg[:4], msg[4:]]
            with self.assertRaises(Violation):
                wire.exchange(connection, 71, step, {})
        check(step.review.expect, expected, {})
        msg = response({"ok": 0, "code": 4886600, "errmsg": "missing version"})
        connection = Mock()
        connection.recv.side_effect = [msg[:4], msg[4:]]
        self.assertFalse(wire.exchange(connection, 71, step, {}))
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 1}, {})

    def test_cannot_silently_downgrade_a_rule(self):
        plan = contract.compile_plans("stable")[0]
        step = plan.steps[0]
        review = SourceReview("api.version", step.expect)
        bad = replace(plan, steps=(replace(step, review=review),))
        with self.assertRaisesRegex(ValueError, "unregistered source review"):
            contract.validate([bad], contract.rulebook())
        self.assertIn("api.required", contract.coverage()["publishedChecks"])

    def test_false_flags_without_version_and_invalid_types_are_distinct(self):
        for key in ("apiStrict", "apiDeprecationErrors"):
            self.assertEqual(classify({"ping": 1}, {key: False}, set(), set()), "api.flag_presence")
            self.assertEqual(classify({"ping": 1}, {key: True}, set(), set()), "api.required")
        for p in contract.compile_plans("stable"):
            for s in p.steps:
                if not {"api.flag_presence", "api.types"}.intersection(s.rules):
                    continue
                wrong = 14 if "api.flag_presence" in s.rules else 4886600
                with self.assertRaises(Violation):
                    check(s.expect, {"ok": 0, "code": wrong, "errmsg": "rejected"}, {})

    def test_strict_bulk_command_is_independent_of_collection_method(self):
        v1 = {r["command"] for r in sources.rows("declarations") if r.get("apiVersion") == "1"}
        self.assertIn("bulkWrite", v1)
        programs = [p for p in contract.compile_plans("stable") if p.name.startswith("stable_bulk_")]
        self.assertEqual(len(programs), 2)
        self.assertEqual({p.steps[0].sequence for p in programs}, {None, ("ops", "nsInfo")})
        for p in programs:
            bad, good, first, second = p.steps
            self.assertEqual(bad.request, {**good.request, "bypassEmptyTsReplacement": False})
            self.assertEqual(bad.sequence, good.sequence)
            self.assertTrue(good.request["apiStrict"])
            self.assertEqual(good.request["apiVersion"], "1")
            self.assertEqual(first.expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "n": 1}])
            self.assertEqual(second.expect.fields["cursor"].fields["firstBatch"], [])

    def test_unstable_fields_are_individual_rejections(self):
        plans = [p for p in contract.compile_plans("stable") if p.name.startswith("stable-unstable-")]
        counts = {}
        for plan in plans:
            insert, *tests, read = plan.steps
            self.assertEqual((insert.command, read.command), ("insert", "find"))
            counts[tests[0].command] = len(tests)
            for step in tests:
                self.assertIn("api.field", step.rules)
                self.assertEqual(len(set(step.request) - {step.command, "apiStrict", "apiVersion",
                                                          "$db", "pipeline", "cursor"}), 1)
                check(step.expect, {"ok": 0, "code": 323, "codeName": "APIStrictError", "errmsg": "bad"}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 0, "code": 14, "codeName": "TypeMismatch", "errmsg": "bad"}, {})
        self.assertEqual(counts, {"aggregate": 5, "find": 12})
