import unittest

import contract
from mongo80.predicate import predicate
from mongo80.terms import Long, Unsupported


class PredicateTests(unittest.TestCase):
    def select(self, docs, selector):
        match = predicate(selector, set())
        return [i for i, doc in enumerate(docs) if match(doc)]

    def test_missing_and_null(self):
        rows = [{}, {"x": None}, {"x": False}, {"x": [1, None]}, {"x": []}]
        self.assertEqual(self.select(rows, {"x": None}), [0, 1, 3])
        self.assertEqual(self.select(rows, {"x": {"$ne": None}}), [2, 4])
        self.assertEqual(self.select(rows, {"x": {"$exists": False}}), [0])
        self.assertEqual(self.select(rows, {"x": {"$type": "null"}}), [1, 3])
        self.assertEqual(self.select(rows, {"x": {"$size": 0}}), [4])

    def test_membership_and_same_element(self):
        rows = [{"n": [1, 7]}, {"n": [4]}, {"n": [7, 1]}]
        bounds = {"$gt": 2, "$lt": 6}
        self.assertEqual(self.select(rows, {"n": bounds}), [0, 1, 2])
        self.assertEqual(self.select(rows, {"n": {"$elemMatch": bounds}}), [1])
        self.assertEqual(self.select(rows, {"n": {"$all": [1, 7]}}), [0, 2])
        self.assertEqual(self.select(rows, {"n": [1, 7]}), [0])

    def test_compound_path_and_exact_order(self):
        rows = [{"n": [{"a": 1, "b": 2}, {"a": 3, "b": 4}]},
                {"n": [{"b": 4, "a": 1}]}, {"n": [{"a": 1, "b": 4}]}]
        self.assertEqual(self.select(rows, {"n.a": 1, "n.b": 4}), [0, 1, 2])
        self.assertEqual(self.select(rows, {"n": {"$elemMatch": {"a": 1, "b": 4}}}), [1, 2])
        self.assertEqual(self.select(rows, {"n": {"a": 1, "b": 4}}), [2])
        self.assertEqual(self.select(rows, {"n.1.b": 4}), [0])

    def test_numeric_bracketing(self):
        rows = [{"n": n} for n in (True, 1, 1.0, Long(1), "1", -7)]
        self.assertEqual(self.select(rows, {"n": 1}), [1, 2, 3])
        self.assertEqual(self.select(rows, {"n": {"$gt": 0}}), [1, 2, 3])
        self.assertEqual(self.select(rows, {"n": {"$type": ["bool", "long"]}}), [0, 3])
        self.assertEqual(self.select(rows, {"n": {"$mod": [3, -1]}}), [5])

    def test_unsupported_forms_rejected_even_without_rows(self):
        for selector in ({"x": {"$unknown": 3}}, {"$or": []}, {"x": {"$options": "i"}},
                         {"x": {"$regex": "[ab]"}}, {"x": {"$type": "other"}}):
            with self.assertRaises(Unsupported):
                self.select([], selector)
