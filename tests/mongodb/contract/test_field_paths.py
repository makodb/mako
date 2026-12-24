"""Keep query path traversal, indexed leaves and expression extraction separate."""

import unittest

from mongo80 import path_cases as cases
from mongo80.aggregation import unwind
from mongo80.expressions import MISSING, value
from mongo80.paths import match_paths
from mongo80.predicate import predicate
from mongo80.terms import Unsupported, check, same_pattern


def ids(rows, selector):
    match = predicate(selector, set())
    return [r["_id"] for r in rows if match(r)]


class FieldPaths(unittest.TestCase):
    def test_published_wrappers(self):
        rows = cases.binary_shapes()
        self.assertEqual(len(rows), 31)
        one = [1, 2, 4, 5, 9]
        two = [3, 4, 5, 6, 8, 9, 10, 12, 13, 17, 20, 21, 25]
        for arg in (42, {"$type": "number"}, {"$in": [41, 42, 43]}, {"$gt": 41}, {"$all": [42]},
                    {"$mod": [42, 0]}):
            self.assertEqual(ids(rows, {"a.0": arg}), one)
        self.assertEqual(ids(rows, {"a.0.0": 42}), two)
        self.assertEqual(ids(rows, {"a.0": {"$exists": False}}), [0])
        for arg in ({"$ne": 42}, {"$nin": [42]}, {"$not": {"$eq": 42}}):
            self.assertEqual(ids(rows, {"a.0": arg}), [i for i in range(31) if i not in one])
        self.assertEqual(ids(rows, {"a": {"$elemMatch": {"0.0": {"$eq": 42}}}}),
                         [7, 8, 9, 10, 16, 17, 20, 21])
        self.assertEqual(ids(rows, {"a.0": {"$all": [{"$elemMatch": {"0": 42}}]}}),
                         [7, 8, 11, 12, 15, 17, 19, 20, 23, 25])

    def test_index_and_field_can_both_supply_a_result(self):
        r = {"a": [5, {"1": 4}, 3]}
        self.assertEqual(match_paths(r, ["a", "1"]), [4, {"1": 4}])
        for arg in (4, {"1": 4}):
            self.assertTrue(predicate({"a.1": arg}, set())(r))
        self.assertFalse(predicate({"a.01": 4}, set())(r))
        rows, queries = cases.huge()
        self.assertEqual([ids(rows, sel) for sel in queries], [[1, 2, 3], [3], [4]])

    def test_terminal_arrays_are_not_implicitly_unwound_after_an_index(self):
        self.assertEqual([ids(cases.nested(), sel) for sel in cases.positional()],
                         [[2], [3], [2], [], [2], [2, 3], [2, 3]])
        selector = {"a.0": {"$elemMatch": {"$eq": 5}}}
        self.assertTrue(predicate(selector, set())({"a": [[5]]}))
        self.assertFalse(predicate(selector, set())({"a": [[[5]]]}))

    def test_missing_does_not_mean_zero_candidates(self):
        rows = cases.nullable()
        for arg in (None, {"$in": [None]}):
            self.assertEqual(ids(rows[:5], {"a.b": arg}), [2, 4])
            self.assertEqual(ids(rows, {"a.b": arg}), [2, 4, 6, 8, 10, 11, 12, 13])
        self.assertEqual(ids(rows, {"a.b": {"$exists": False}}), [2, 3, 9, 11, 12, 13])
        self.assertEqual(ids(rows, {"a.b": {"$type": "null"}}), [6, 8, 10])
        self.assertEqual(ids(rows, {"a.b": {"$size": 0}}), [7])
        self.assertEqual(ids(rows, {"a.b": {"$ne": None}}), [1, 3, 5, 7, 9])

    def test_expression_collects_values_without_flattening_or_indexing(self):
        rows = cases.branches()
        self.assertEqual(value("$a.b", rows[1], set()), [4, None])
        self.assertEqual(value("$a.b", rows[2], set()), [[1, 2], [], [4]])
        self.assertEqual(value("$$ROOT.a.b.x", rows[3], set()), [[1, 2], [4]])
        self.assertEqual(value("$a.0", rows[0], set()), [])
        self.assertEqual(value("$a.0.b", rows[8], set()), [7, 8])
        self.assertEqual(value("$a.b", rows[9], set()), [])
        self.assertIs(value("$a.b", rows[-1], set()), MISSING)
        self.assertEqual(value("$$xs.1", {}, set(), {"xs": [1, 2, 3]}), [])
        with self.assertRaises(Unsupported):
            unwind(rows, "$a.b", set())

    def test_unchanged_result_under_hint_and_c_cursor(self):
        for h, c in zip(cases.histories(), cases.clients(), strict=True):
            queries = [step for step in h.steps if step.command == "aggregate"]
            reads = [step for step in h.steps if step.command == "find" and "projection" in step.request]
            client = [step for step in c.steps if step.command == "aggregate"]
            self.assertEqual(len(queries), len(client))
            for i, step in enumerate(queries):
                expected = step.expect.fields["cursor"].fields["firstBatch"]
                self.assertTrue(same_pattern(client[i].expect.fields["rows"], expected))
                for hit in reads[i::len(queries)]:
                    check(hit.expect.fields["cursor"].fields["firstBatch"], expected, {})
                    self.assertIn("hint", hit.request)
                    self.assertIn(hit.request["hint"], ({"$natural": 1}, "path_1"))
            if h.name in ("paths_nested", "paths_nullable"):
                self.assertEqual(len(reads), 2 * len(queries))
            self.assertEqual(h.steps[-1].command, "find")
            self.assertEqual(c.steps[-1].command, "find")
