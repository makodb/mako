"""Routing, publication, code placement and a visible result despite a failed acknowledgment."""

from dataclasses import replace
import unittest

import contract
from mongo80 import routed_concerns as modes
from mongo80.terms import Long, Violation, check


class RouterModes(unittest.TestCase):
    def test_distinct_receipts_and_postconditions_in_each_case(self):
        for case in modes.CASES:
            for missing in (False, True):
                with self.subTest(case=case, missing=missing):
                    plan = modes.history(case, missing)
                    index, = [i for i, s in enumerate(plan.steps) if "writeConcern" in s.request]
                    before, op, after = plan.steps[:index], plan.steps[index], plan.steps[index + 1:]
                    self.assertIn("find", [s.command for s in after])
                    self.assertEqual(op.request["writeConcern"]["w"], "invalid" if missing else "majority")
                    if missing and case in modes.OUTPUTS:
                        for code, name in ((79, "UnknownReplWriteConcern"), (64, "WriteConcernFailed")):
                            failure = {"ok": 0, "code": code, "codeName": name, "errmsg": "missing"}
                            check(op.expect, failure, {})
                            for wrong in ({"ok": 1}, {"code": 9}, {"writeConcernError": failure}, {"result": "out"}):
                                with self.assertRaises(Violation):
                                    check(op.expect, {**failure, **wrong}, {})
                    elif missing and case != "rename":
                        self.assertEqual(op.expect.fields["writeConcernError"].fields["code"].value,
                                         64 if case == "insert" else 79)
                    else:
                        self.assertIn("writeConcernError", op.expect.absent)
                    if case == "indexes":
                        self.assertEqual(len(op.expect.fields["raw"].required), 2)
                        self.assertEqual(sum(s.command == "listIndexes" for s in after), 3)
                    if case == "rename":
                        self.assertEqual([s.request["find"] for s in before[-2:]], ["leaves", "needles"])
                        self.assertEqual([s.request["find"] for s in after[:2]], ["leaves", "needles"])
                        self.assertEqual(before[-2].expect.fields["cursor"].fields["firstBatch"],
                                         after[1].expect.fields["cursor"].fields["firstBatch"])

    def test_failed_replacement_and_failed_merge_have_different_destinations(self):
        for case in modes.OUTPUTS:
            for missing in (False, True):
                plan = modes.history(case, missing)
                target = [s for s in plan.steps if s.request.get("find") == "destination"
                          and "partition.resident" not in s.rules][-1]
                ns = target.request["$db"] + ".destination"
                self.assertEqual(target.request["$db"].endswith("_other"), case.endswith("_cross"))
                rows = [{"_id": -1, "value": 40}] + [{"_id": i, "value": v}
                                                     for i, v in ((1, 3), (2, 11), (3, 9))]
                if case.startswith("merge"):
                    self.assertEqual(len([s for s in plan.steps if s.command == "moveChunk"]),
                                     2 if "_all" in case else 1)
                    valid, invalid = rows, rows[:1]
                elif missing:
                    valid, invalid = [], rows[1:]
                else:
                    continue
                for data in (valid, invalid):
                    reply = {"ok": 1, "cursor": {"ns": ns, "id": Long(0), "firstBatch": data}}
                    if data is valid:
                        check(target.expect, reply, {})
                    else:
                        with self.assertRaises(Violation):
                            check(target.expect, reply, {})

    def test_unreviewed_migration_cannot_be_substituted(self):
        plan = modes.history("merge_all", True)
        steps = list(plan.steps)
        i = next(i for i, s in enumerate(steps) if s.command == "moveChunk")
        steps[i] = replace(steps[i], request={**steps[i].request, "to": "outside"})
        with self.assertRaisesRegex(ValueError, "invalid two-shard schedule"):
            contract.validate([replace(plan, steps=tuple(steps))], contract.rulebook())

    def test_same_numeric_value_cannot_replace_a_migration_boolean(self):
        plan = modes.history("insert", False)
        steps = list(plan.steps)
        i = next(i for i, s in enumerate(steps) if s.command == "moveChunk")
        steps[i] = replace(steps[i], request={**steps[i].request, "_waitForDelete": 1})
        self.assertEqual(plan.steps, tuple(steps))
        with self.assertRaisesRegex(ValueError, "invalid two-shard schedule"):
            contract.validate([replace(plan, steps=tuple(steps))], contract.rulebook())

    def test_combined_errors_occupy_distinct_shard_positions(self):
        step, = [s for s in modes.history("insert", True).steps if "rmode.batch" in s.rules]
        first = '{ code: 79, errmsg: "no such mode" } at east'
        second = '{ code: 79, errmsg: "no such mode" } at config'
        detail = {"code": 64, "codeName": "WriteConcernFailed"}
        symbolic = 'UnknownReplWriteConcern: unknown mode at east'
        both = '{ "code": 79, "codeName": "UnknownReplWriteConcern" } at east'
        for left, right in ((symbolic, second), (both, second), (first, second), (second, first)):
            text = "multiple errors reported : " + left + " :: and :: " + right
            reply = {"ok": 1, "n": 2, "writeConcernError": dict(detail, errmsg=text)}
            check(step.expect, reply, {})
            with self.assertRaises(Violation):
                check(step.review.expect, reply, {})
        for wrong in ('{ code: 64, errmsg: "79 errors" } at east', symbolic.replace("Unknown", "Other"),
                      both.replace("79", "64"), both.replace("Unknown", "Other"), symbolic.replace(":", "B:")):
            with self.assertRaises(Violation):
                check(step.expect, dict(reply, writeConcernError=dict(detail, errmsg=wrong + " :: and :: " + second)), {})
        for bad in (first, first + " :: and :: " + first, text.replace("79", "179", 1),
                    text.replace("east", "other"), text + " :: and :: " + second, text.replace("79", "64")):
            with self.assertRaises(Violation):
                check(step.expect, dict(reply, writeConcernError=dict(detail, errmsg=bad)), {})
        for key, value in (("code", 79), ("codeName", "WriteConcernTimeout")):
            with self.assertRaises(Violation):
                check(step.expect, dict(reply, writeConcernError={**detail, "errmsg": text, key: value}), {})

    def test_routed_update_keeps_a_separate_public_detail_requirement(self):
        step, = [s for s in modes.history("update", True).steps if "rmode.batch" in s.rules]
        problem = {"code": 79, "codeName": "UnknownReplWriteConcern", "errmsg": "not configured"}
        reply = {"ok": 1, "n": 1, "nModified": 1, "writeConcernError": problem}
        for extra in ({}, {"errInfo": {}}):
            example = dict(reply, writeConcernError={**problem, **extra})
            check(step.expect, example, {})
            with self.assertRaises(Violation):
                check(step.review.expect, example, {})
        wc = {"w": "invalid", "provenance": "clientSupplied"}
        problem["errInfo"] = {"writeConcern": wc}
        check(step.expect, reply, {})
        check(step.review.expect, reply, {})
        for info in ({"writeConcern": dict(wc, w=1)}, {"wtimeout": True}, None):
            with self.assertRaises(Violation):
                check(step.expect, dict(reply, writeConcernError=dict(problem, errInfo=info)), {})

    def test_literal_readbacks_continue_only_after_the_measured_write(self):
        import run

        for case in modes.CASES:
            plan = modes.history(case, True)
            i, = [n for n, s in enumerate(plan.steps, 1) if "writeConcern" in s.request]
            self.assertTrue(run.independent_tail(plan, i))
            self.assertFalse(run.independent_tail(plan, i - 1))
            changed = replace(plan.steps[-1], request={"insert": "unknown", "$db": "extra"})
            self.assertFalse(run.independent_tail(replace(plan, steps=(*plan.steps[:-1], changed)), i))
            wrong = replace(plan.steps[-1], request={"find": "unknown", "$db": "extra"})
            self.assertFalse(run.independent_tail(replace(plan, steps=(*plan.steps[:-1], wrong)), i))
