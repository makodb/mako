import unittest

import contract

from mongo80 import window_cases as cases
from mongo80.aggregation import pipeline
from mongo80.terms import Bag, Unsupported, Violation, check


class WindowTests(unittest.TestCase):
    def test_filtered_suite_includes_every_window_case_and_no_cursor_cases(self):
        plans = contract.compile_plans("windows")
        self.assertEqual([h.name for h in plans], [h.name for h in (*cases.histories(), *cases.clients())])
        self.assertTrue(all(any(s.command == "aggregate" for s in h.steps) for h in plans))
        self.assertTrue(set(h.name for h in plans).isdisjoint(h.name for h in contract.compile_plans("cursors")))

    def test_window_order_never_establishes_output_order(self):
        rules = set()
        result = pipeline(cases.samples(), cases.rolling()[:1], rules)
        self.assertIsInstance(result, Bag)
        self.assertIn("window.sum", rules)
        self.assertNotIn("acc.sum", rules)
        with self.assertRaises(Unsupported):
            pipeline(cases.samples(), cases.rolling()[:1] + [{"$limit": 2}], set())
        ordered = pipeline(cases.samples(), cases.rolling(), set())
        self.assertEqual(ordered[1]["all"], [2, 6, 4])
        self.assertEqual(ordered[1]["total"], 12)
        self.assertEqual(ordered[-1]["all"], [8])
        self.assertEqual(cases.samples()[0]["_id"], 4)

    def test_rank_and_dense_rank_have_different_gaps_and_reset_at_partition(self):
        rows = pipeline(cases.tie_rows(), cases.ranks(1), set())
        self.assertEqual([row["r"] for row in rows], [2, 1, 4, 2, 1, 4, 1, 3])
        self.assertEqual([row["dense"] for row in rows], [2, 1, 3, 2, 1, 3, 1, 2])
        positional = cases.stage({"n": {"$documentNumber": {}}}, {"k": 1})
        with self.assertRaises(Unsupported):
            pipeline(cases.tie_rows(), [positional], set())

    def test_empty_frames_are_operator_specific(self):
        stage = cases.stage(cases.aggregates({"documents": [-1, -1]}), {"k": 1})
        rows = pipeline(cases.samples(), cases.ordered(stage), set())
        for row in (rows[0], rows[2], rows[-1]):
            for key in ("n", "total"):
                self.assertEqual(row[key], 0)
            for key in ("all", "set"):
                self.assertEqual(row[key], [])
            for key in ("lo", "hi", "mean", "first", "last"):
                self.assertIsNone(row[key])

    def test_date_and_number_ranges_use_values_and_include_endpoints(self):
        for name, unit in (("k", {}), ("at", {"unit": "second"})):
            output = {"n": {"$count": {}, "window": {"range": [-2, 1], **unit}}}
            rows = pipeline(cases.samples(), cases.ordered(cases.stage(output, {name: 1})), set())
            self.assertEqual([row["n"] for row in rows], [1, 2, 1, 2, 1, 2, 1])

    def test_signed_shift_never_crosses_the_partition_boundary(self):
        rows = pipeline(cases.samples(), cases.shifts(), set())
        self.assertEqual(rows[5]["pos"], 1)
        self.assertIsNone(rows[5]["prev"])
        self.assertEqual(rows[5]["later"], 12)
        self.assertEqual(rows[-1]["later"], -1)
        self.assertEqual(rows[-1]["same"], 7)

    def test_all_invalid_windows_require_failure_and_no_effects(self):
        case = next(p for p in cases.histories() if p.name == "aggregate-invalid_windows")
        self.assertEqual(case.steps[-1].command, "find")
        self.assertEqual(len(case.steps[1:-1]), 10)
        for step in case.steps[1:-1]:
            self.assertTrue(any(k.startswith("window.") for k in step.rules))
            check(step.expect, {"ok": 0, "code": 2, "errmsg": "bad window"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})

    def test_selection_roles_have_separate_evidence(self):
        rules = set()
        rows = pipeline([{"_id": 1, "v": [3, None, 8, 8, 2, 1]}],
                        cases.project(**cases.ends(2, "$v")), rules)
        self.assertTrue({"expr.firstn", "expr.lastn", "expr.minn", "expr.maxn"} <= rules)
        self.assertEqual(rows[0]["firstN"], [3, None])
        self.assertEqual(rows[0]["lastN"], [2, 1])
        check(rows[0]["minN"], [2, 1], {})
        check(rows[0]["maxN"], [8, 8], {})
        with self.assertRaises(Violation):
            check(rows[0]["maxN"], [8, 3], {})
        with self.assertRaises(Violation):
            check(rows[0]["firstN"], [None, 3], {})
        self.assertFalse(any(r.startswith(("acc.", "window.")) for r in rules))

    def test_ranked_output_uses_inner_sort_after_frame_and_only_within_partition(self):
        rules = set()
        row = pipeline(cases.samples(), cases.leaders(-1), rules)[5]
        self.assertEqual((row["_id"], row["top"], row["bottom"]), (6, 2, 4))
        self.assertEqual(row["firstN"], [6, 4])
        self.assertEqual(row["lastN"], [4, 6])
        check(row["topN"], [6, 2], {})
        check(row["bottomN"], [4, 6], {})
        for bad in ([5, 6], [4, 6], [2, 2]):
            with self.assertRaises(Violation):
                check(row["topN"], bad, {})
        self.assertIn("window.topn", rules)
        self.assertNotIn("acc.topn", rules)
        self.assertNotIn("expr.firstn", rules)
        with self.assertRaises(Unsupported):
            pipeline(cases.samples(), [{"$group": {"_id": None, "t": {
                "$top": {"sortBy": {"v": -1}, "output": "$_id"}}}}], set())

    def test_empty_selections_omit_the_field_while_null_arrays_keep_it(self):
        plans = {h.name: h for h in cases.selections()}
        for name in ("first", "last"):
            step = plans["aggregate-empty_array_" + name].steps[1]
            self.assertIn("selection.absent", step.rules)
            self.assertEqual(step.review.rule, "selection.empty")
        self.assertNotIn("selection.absent", plans["aggregate-absent_array_ends"].steps[1].rules)
        for step in plans["aggregate-bad_array_selections"].steps[1:-1]:
            self.assertTrue({"selection.count", "selection.input"}.intersection(step.rules))
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        result = pipeline([{"_id": 1, "a": []}], cases.project(head={"$first": "$a"}), set())
        self.assertEqual(result, [{"_id": 1}])
        with self.assertRaises(Violation):
            check(result, [{"_id": 1, "head": None}], {})
