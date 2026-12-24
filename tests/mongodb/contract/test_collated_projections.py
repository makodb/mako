"""Comparison context must cross projection and variable boundaries."""

import unittest

from mongo80 import aggregation, collated_projections as projections, stable_client
from mongo80.collated_sets import BINARY, ENGLISH, FRENCH
from mongo80.terms import Unsupported, Violation, check


def rows(form):
    h = next(p for p in projections.programs(False) if p.name == "collated_projection_" + form)
    return [s.expect.fields["cursor"].fields["firstBatch"] for s in h.steps if s.command == "aggregate"]


def project(expr, mode=ENGLISH):
    return aggregation.pipeline([{"_id": 1}], [{"$project": {"out": expr}}], set(), mode=mode)[0]["out"]


class CollatedExpressions(unittest.TestCase):
    def test_comparators_inherit_and_can_be_reset(self):
        inherited, explicit, simple = rows("case")
        self.assertEqual(inherited, explicit)
        self.assertEqual(inherited[0], {"_id": 1, "cmp": 0, "eq": True, "ne": False, "gt": False,
                                        "gte": True, "lt": False, "lte": True})
        self.assertEqual([r["cmp"] for r in simple], [-1, 1])
        self.assertEqual([r["eq"] for r in simple], [False, False])
        self.assertFalse(project({"$eq": ["$absent", "a"]}))

    def test_numeric_order_is_local_to_comparison(self):
        lexical, numeric = rows("digits")
        self.assertEqual([r["cmp"] for r in lexical], [1, -1, 0, -1])
        self.assertEqual([r["cmp"] for r in numeric], [-1, 1, 0, -1])
        self.assertEqual([r["text"] for r in numeric], [1, -1, 0, -1])
        self.assertTrue(numeric[0]["lt"] and not lexical[0]["lte"])

    def test_array_position_respects_bounds_but_substring_positions_stay_literal(self):
        [collated], [binary] = rows("search")
        self.assertEqual(collated, {"_id": 1, "found": True, "first": 3, "bounded": 3, "next": 5,
                                    "byte": 5, "point": 5, "split": ["abc"]})
        self.assertEqual(binary, {**collated, "found": False, "first": 5, "bounded": -1})
        self.assertFalse(project({"$in": ["a", ["B", "b"]]}))
        self.assertEqual(project({"$indexOfArray": [["a", "A"], "A", 1, 2]}), 1)

    def test_set_classes_and_spelling(self):
        [row], [explicit], [simple] = rows("sets")
        self.assertEqual(row, explicit)
        self.assertTrue(row["subset"] and row["same"])
        self.assertFalse(simple["subset"] or simple["same"])
        check(row["union"], ["A", "d", "B", "c"], {})
        check(row["common"], ["b", "a"], {})
        check(row["difference"], ["c"], {})
        check(simple["common"], [], {})
        for field, wrong in (("union", ["A", "c", "B", "D"]), ("common", ["A", "a"]),
                             ("common", ["a"]), ("difference", ["c", "b"])):
            with self.assertRaises(Violation):
                check(row[field], wrong, {})

    def test_subexpressions_see_the_parent_collation_without_changing_the_input(self):
        [folded], [explicit], [simple] = rows("scope")
        self.assertEqual(folded, explicit)
        self.assertEqual(folded, {"_id": 1, "filtered": ["a", "A", "c", "C"],
                                   "mapped": [True, False, True, False, False, False], "local": "yes",
                                   "sum": 7, "branch": "folded", "zipped": [[0, 1], [2, 3], [4, 5]]})
        self.assertEqual(simple, {"_id": 1, "filtered": None, "mapped": [False] * 6,
                                  "local": "no", "sum": None, "branch": "binary", "zipped": [[1, 0], [3, 2], [0, 4]]})
        arg = {"vars": {"x": {"$eq": ["A", "a"]}}, "in": "$$x"}
        self.assertIs(project({"$let": arg}), True)
        self.assertIs(project({"$let": arg}, BINARY), False)

    def test_accent_and_case_level_reach_membership(self):
        hitsets = [[r["_id"] for r in view if r["same"]] for view in rows("accent")]
        self.assertEqual(hitsets, [[0, 1, 2, 3], [0, 2], [0, 3], [0], [0]])
        self.assertTrue(project({"$setEquals": [["cafe", "café"], ["CAFE"]]}, FRENCH))
        self.assertFalse(project({"$setEquals": [["cafe", "café"], ["CAFE"]]}, {**FRENCH, "strength": 2}))

    def test_client_omission_and_every_projected_field(self):
        for h, c in zip(projections.programs(False), stable_client.ordinary(projections.programs(True)), strict=True):
            for step, call in zip(h.steps, c.steps, strict=True):
                if step.command != "aggregate":
                    continue
                self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], call.expect.fields["rows"])
                event, = call.expect.fields["events"]
                sent = event["command"]
                if "collation" in step.request:
                    self.assertEqual(sent.fields["collation"], step.request["collation"])
                else:
                    self.assertIn("collation", sent.absent)
                    with self.assertRaises(Violation):
                        check(sent, {**sent.fields, "collation": ENGLISH}, {})

    def test_no_guess_outside_the_finite_domain(self):
        for expr in ({"$lt": ["a", "b"]}, {"$eq": [["A"], ["a"]]}, {"$eq": ["café", "cafe"]},
                     {"$in": ["a", [["a"]]]}, {"$sortArray": {"input": ["a", "B"], "sortBy": 1}},
                     {"$cond": [True, 1, {"$unsupported": 2}]}):
            with self.assertRaises(Unsupported):
                project(expr)
        with self.assertRaises(Unsupported):
            project({"$gt": ["02", "1"]}, {"locale": "en_US", "numericOrdering": True})
