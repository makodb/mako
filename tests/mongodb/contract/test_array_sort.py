"""Published sort vectors and independent checks of multikey choice."""

import unittest

from mongo80 import bson_types, query, sort_cases as cases, sort_keys
from mongo80.terms import Long, Undefined, Unsupported, Violation, check


def order(rows, spec):
    return [row["_id"] for row in query.order(rows, spec, set())]


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ArraySort(unittest.TestCase):
    def test_sorting_whole_values_is_distinct_from_selecting_a_key(self):
        key = bson_types.comparison_key
        self.assertLess(key([1, 8]), key([2, 0]))
        self.assertLess(key({"z": 1}), key({"a": "a"}))
        self.assertLess(key({"a": 9}), key({"b": 1}))
        self.assertLess(key({"a": 1}), key({"a": Long(1), "b": 0}))
        self.assertNotEqual(key({"a": 1, "b": 2}), key({"b": 2, "a": 1}))
        self.assertLess(key(Undefined()), key(None))
        self.assertEqual(order(cases.basic(), {"a": 1, "_id": 1}), [2, 5, 9, 3, 8, 6, 1, 4, 7])
        self.assertEqual(order(cases.basic(), {"a": -1, "_id": 1}), [7, 4, 6, 1, 3, 8, 2, 5, 9])

    def test_multilevel_arrays_and_tie_suffix(self):
        for docs, field, ascending, descending in (
                (cases.double_path(), "a.b", [2, 9, 4, 5, 8, 1, 3, 7, 6, 10, 11],
                 [11, 10, 7, 6, 8, 3, 9, 1, 4, 5, 2]),
                (cases.triple_path(), "a.b.c", [2, 3, 9, 5, 7, 4, 8, 1, 6], [6, 8, 5, 9, 1, 4, 3, 7, 2]),
                (cases.siblings(inner=True), "a.0.b", [7, 1, 2, 5, 8, 3, 4, 6, 9], [9, 3, 6, 1, 4, 5, 8, 2, 7])):
            self.assertEqual(order(docs, {field: 1, "_id": 1}), ascending)
            self.assertEqual(order(docs, {field: -1, "_id": 1}), descending)
        self.assertEqual(order(cases.double_path(), {"a.b": 1, "_id": -1}), [9, 2, 5, 4, 8, 3, 1, 7, 6, 11, 10])

    def test_common_prefix_never_combines_independent_minima(self):
        expected = [[2, 5, 1, 4, 6, 3, 8, 7, 9], [3, 6, 1, 4, 2, 5, 9, 7, 8],
                    [7, 6, 4, 9, 5, 8, 1, 2, 3], [8, 5, 9, 4, 6, 7, 3, 2, 1]]
        for second in ("a.b", "a"):
            for spec, wanted in zip(cases.directions("a.c", second), expected, strict=True):
                self.assertEqual(order(cases.siblings(), spec), wanted)
        docs = cases.siblings(inner=True)
        self.assertEqual(order(docs, {"a.c": 1, "a.b": 1, "_id": 1}), [6, 1, 2, 5, 3, 4, 7, 8, 9])
        self.assertEqual(order(docs, {"a.b": -1, "a": -1, "_id": 1}), [3, 9, 8, 5, 1, 4, 6, 2, 7])

    def test_parallel_detection_is_local_to_one_document_and_branch(self):
        for _, rows, ordering in cases.errors():
            with self.assertRaises(sort_keys.ParallelArrays):
                order(rows, ordering)
        ordering = {"a.x": 1, "a.y": -1, "_id": 1}
        independent = {"x": [1], "y": [2]}
        with self.assertRaises(sort_keys.ParallelArrays):
            order(cases.rows([[independent]]), ordering)
        ordered = order(cases.rows([[{"x": [1], "y": 5}, {"x": 2, "y": [2]}]]), ordering)
        self.assertEqual(ordered, [1])
        for h in list(cases.histories())[-3:]:
            for step in h.steps[1:3]:
                for code in (2, 171):
                    check(step.expect, {"ok": 0, "code": code, "errmsg": "parallel"}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 0, "code": 9, "errmsg": "parse error"}, {})

    def test_explicit_position_does_not_unwind_the_selected_array(self):
        docs = cases.rows([1, Undefined(), None, {}, [], [1], [[1]], {}, [Undefined()]])
        self.assertEqual(order(docs, {"a.0": 1, "_id": 1}), [9, 1, 2, 3, 4, 5, 8, 6, 7])
        with self.assertRaises(Unsupported):
            order(cases.rows([[{"0": 1}]]), {"a.0": 1, "_id": 1})
        with self.assertRaises(Unsupported):
            query.order([{"v": 0}, {"v": [3, 0]}], {"v": 1}, set(), allow_unique=True)

    def test_limited_and_hinted_results_and_c_cursors(self):
        clients = list(cases.clients())
        self.assertEqual(len(clients), 12)
        for plan, client in zip(list(cases.histories())[:-3], clients, strict=True):
            steps = [s for s in plan.steps[1:-1] if s.command in ("find", "aggregate")]
            for i in range(4):
                full = batch(steps[i * 4])
                if plan.name == "sort_array" and i == 0:
                    self.assertEqual([item["_id"] for item in full], [4, 1, 2, 5])
                for offset in range(i * 4, len(steps), 16):
                    for j in range(4):
                        check(batch(steps[offset + j]), full if j < 2 else full[:3], {})
                for j in (1, 2):
                    check(client.steps[i * 2 + j].expect.fields["rows"], full, {})
