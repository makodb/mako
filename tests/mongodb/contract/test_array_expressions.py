import unittest

from mongo80 import array_cases as cases
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure, MISSING, value
from mongo80.terms import Unsupported, Violation, check


class ArrayExpressionTests(unittest.TestCase):
    def test_omitted_position_is_distinct_from_null(self):
        rows = [{"_id": 1}, {"_id": 2, "a": []}, {"_id": 3, "a": [None]}]
        expected = pipeline(rows, cases.project(first={"$arrayElemAt": ["$a", 0]}), set())
        self.assertEqual(expected, [{"_id": 1, "first": None}, {"_id": 2}, {"_id": 3, "first": None}])
        with self.assertRaises(Violation):
            check(expected, [expected[0], {"_id": 2, "first": None}, expected[2]], {})
        self.assertIs(value({"$arrayElemAt": ["$a", -2]}, rows[-1], set()), MISSING)

    def test_variable_binding_does_not_mutate_the_parent(self):
        env = {"v": 77, "this": 81}
        expr = {"$map": {"input": [[1], [2, 3]], "as": "v",
                         "in": {"$map": {"input": "$$v", "in": ["$$v", "$$this"]}}}}
        self.assertEqual(value(expr, {}, set(), env), [[[[1], 1]], [[[2, 3], 2], [[2, 3], 3]]])
        self.assertEqual(env, {"v": 77, "this": 81})

    def test_each_fold_step_has_the_preceding_value(self):
        data = cases.samples()
        rows = pipeline(data, cases.traversal(), set())
        self.assertEqual(rows[0]["left"], [10, *data[0]["a"]])
        self.assertEqual(rows[0]["right"], data[0]["a"][::-1])
        self.assertEqual(rows[0]["subset"], [4, 2])
        self.assertEqual(rows[0]["all"], [4, 2, 3])
        self.assertEqual(rows[1]["left"], [10])
        self.assertEqual(data, cases.samples())

    def test_nonarrays_and_nulls_have_operator_specific_effects(self):
        for field in ({}, {"a": None}):
            result = pipeline([{"_id": 1, **field}], cases.nullable(), set())[0]
            self.assertFalse(result["array"])
            self.assertIsNone(result["fold"])
            self.assertIsNone(result["reverse"])
            self.assertEqual(result["safe"], "missing")
            with self.assertRaises(ExpressionFailure):
                value({"$size": "$a"}, field, set())
        with self.assertRaises(ExpressionFailure):
            value({"$reverseArray": "$a"}, {"a": 1}, set())

    def test_zip_shorter_and_longer_arrays_and_signed_ranges(self):
        rows = pipeline(cases.samples(), cases.transpose(), set())
        self.assertEqual(rows[0]["simple"], [[4, 8], [1, 9]])
        self.assertEqual(rows[0]["filled"][-1], [3, -2])
        self.assertEqual(rows[1]["padded"], [[None, 4]])
        self.assertEqual(rows[2]["descending"], [8, 5, 2])
        self.assertEqual(rows[2]["none"], [])
        with self.assertRaises(Unsupported):
            value({"$range": [0, 2000000]}, {}, set())
        with self.assertRaises(ExpressionFailure):
            value({"$range": [0, 20, 0]}, {}, set())

    def test_ambiguous_sort_does_not_generate_an_order(self):
        items = [{"k": 1, "v": 2}, {"k": 1, "v": 1}]
        row = {"a": items}
        spec = {"input": "$a", "sortBy": {"k": 1}}
        with self.assertRaises(Unsupported):
            value({"$sortArray": spec}, row, set())
        spec["sortBy"]["v"] = 1
        self.assertEqual(value({"$sortArray": spec}, row, set()), items[::-1])

    def test_invalid_argument_histories_require_failure_before_checking_data(self):
        failures = [h for h in cases.histories() if "bad_array" in h.name]
        self.assertEqual(len(failures), 2)
        for h in failures:
            self.assertEqual(h.steps[-1].command, "find")
            for s in h.steps[1:-1]:
                with self.assertRaises(Violation):
                    check(s.expect, {"ok": 1, "cursor": {"id": 0, "firstBatch": []}}, {})
                check(s.expect, {"ok": 0, "code": 2, "errmsg": "invalid"}, {})


class SetExpressionTests(unittest.TestCase):
    def test_set_result_is_unordered_but_duplicate_free(self):
        pattern = value({"$setUnion": [[1, 1, 2], [1, 3], [2, 3]]}, {}, set())
        check(pattern, [3, 2, 1], {})
        for wrong in ([1, 2], [1, 2, 3, 3], [1, 2, 2], [True, 2, 3]):
            with self.assertRaises(Violation):
                check(pattern, wrong, {})

    def test_top_level_only_and_bson_equality(self):
        nested = value({"$setIntersection": [[[True], False, 0], [[True], 0]]}, {}, set())
        check(nested, [0, [True]], {})
        with self.assertRaises(Violation):
            check(nested, [False, [True]], {})
        with self.assertRaises(Violation):
            check(nested, [0, True], {})
        self.assertFalse(value({"$setEquals": [[[1, 2]], [[2, 1]]]}, {}, set()))
        self.assertTrue(value({"$setEquals": [[1, 2, 2], [2, 1]]}, {}, set()))

    def test_unknown_set_order_does_not_enter_positional_evaluation(self):
        both = {"$setUnion": [[1], [2]]}
        with self.assertRaises(Unsupported):
            value({"$arrayElemAt": [both, 0]}, {}, set())
        self.assertTrue(value({"$setIsSubset": [[2], both]}, {}, set()))
        self.assertTrue(value({"$in": [2, both]}, {}, set()))

    def test_array_quantification_does_not_flatten(self):
        for items, every, some in (([], True, False), ([None, 0, False], False, False),
                                   ([[False], []], True, True), ([0, -2], False, True)):
            self.assertIs(value({"$allElementsTrue": [items]}, {}, set()), every)
            self.assertIs(value({"$anyElementTrue": [items]}, {}, set()), some)
        self.assertIs(value({"$not": [""]}, {}, set()), False)
        self.assertIs(value({"$and": []}, {}, set()), True)
        self.assertIs(value({"$or": []}, {}, set()), False)
