import unittest

import contract
from mongo80.reductions import total
from mongo80.aggregation import pipeline
from mongo80.expressions import value
from mongo80.model import Model
from mongo80.terms import Bag, Kind, Long, Unsupported, Violation, check


class AggregationTests(unittest.TestCase):
    def test_update_domain_and_failed_compilation(self):
        m = Model("writes", "c")
        m.issue({"insert": "c", "documents": [{"_id": 1, "v": 4}]})
        for op in ({"u": [{"$match": {}}]}, {"u": [{"$limit": 1}]},
                   {"u": [{"$set": {"_id": 3}}]},
                   {"u": [{"$unset": "x"}], "arrayFilters": []},
                   {"u": {"$set": {"v": 0}}, "c": {"k": 1}}):
            with self.assertRaises(Unsupported):
                m.issue({"update": "c", "updates": [{"q": {}, **op}]})
            self.assertEqual(m.state.data[1], {"_id": 1, "v": 4})
            self.assertEqual(len(m.steps), 1)
        m.issue({"update": "c", "updates": [
            {"q": {}, "u": [{"$set": {"v": 0}}, {"$set": {"v": 4}}]}]})
        check(m.steps[-1].expect, {"ok": 1, "n": 1, "nModified": 0}, {})

    def test_same_stage_reads_and_nested_scope(self):
        rows = [{"_id": 1, "v": 4}]
        stages = [{"$set": {"v": 3, "old": "$v", "n": "$$n"}},
                  {"$addFields": {"new": "$v", "values": {
                      "$let": {"vars": {"n": 1, "previous": "$$n"},
                               "in": ["$$n", "$$previous"]}}}},
                  {"$set": {"after": "$$n"}}]
        result = pipeline(rows, stages, set(), {"n": 7})
        check([{"_id": 1, "v": 3, "old": 4, "new": 3, "n": 7, "values": [1, 7], "after": 7}],
              result, {})
        self.assertEqual(rows, [{"_id": 1, "v": 4}])
        with self.assertRaises(Unsupported):
            pipeline(rows, stages, set(), {"n": "$v"})

    def test_conditional_absence_and_false(self):
        rows = [{"_id": 1, "v": None}, {"_id": 2, "v": False}, {"_id": 3}]
        spec = {"_id": 0, "a": {"$ifNull": ["$v", "fallback"]},
                "b": {"$cond": [{"$eq": ["$v", None]}, "null", "$$REMOVE"]},
                "c": ["$v", {"$literal": "$v"}]}
        result = pipeline(rows, [{"$sort": {"_id": 1}}, {"$project": spec}], set())
        check([{"a": "fallback", "b": "null", "c": [None, "$v"]},
               {"a": False, "c": [False, "$v"]},
               {"a": "fallback", "c": [None, "$v"]}], result, {})

    def test_unpredictable_double_is_constrained(self):
        pattern = value({"$rand": {}}, {}, set())
        self.assertIs(pattern, Kind.UNIT_DOUBLE)
        for number in (0.03, 0.98):
            check(pattern, number, {})
        for invalid in (None, 0, False, -0.1, 1.1, float("nan")):
            with self.assertRaises(Violation):
                check(pattern, invalid, {})

    def test_fold_order_is_not_group_order(self):
        rows = [{"_id": i, "k": i % 2} for i in range(5)]
        group = {"$group": {"_id": "$k", "order": {"$push": "$_id"}, "keys": {"$addToSet": "$k"}}}
        with self.assertRaises(Unsupported):
            pipeline(rows, [group], set())
        result = pipeline(rows, [{"$sort": {"_id": -1}}, group], set())
        self.assertIsInstance(result, Bag)
        odd = {"_id": 1, "order": [3, 1], "keys": [1]}
        even = {"_id": 0, "order": [4, 2, 0], "keys": [0]}
        check(result, [odd, even], {})
        check(result, [even, odd], {})
        for wrong in ({"keys": [0, 0]}, {"order": [0, 2, 4]}):
            with self.assertRaises(Violation):
                check(result, [odd, {**even, **wrong}], {})

    def test_count_equivalence_including_empty(self):
        for n in range(6):
            rows = [{"_id": i} for i in range(n)]
            count = pipeline(rows, [{"$count": "n"}], set())
            self.assertEqual(count, [{"n": n}] if n else [])
            for expr in ({"$sum": 1}, {"$count": {}}):
                derived = pipeline(rows, [{"$group": {"_id": None, "n": expr}},
                                          {"$project": {"_id": 0}}], set())
                self.assertEqual(derived, count)

    def test_numeric_width_and_absence(self):
        for numbers, expected in (([Long(1), 2], Long(3)), ([1, 2], 3), ([Long(2), 0.5], 2.5),
                                  ([-(2**31), -1], Long(-(2**31) - 1)), ([], 0)):
            check(expected, total(numbers), {})
        check(float(2**63), total([Long(2**63 - 1), 1]), {})
        with self.assertRaises(Unsupported):
            total([Long(2**63 - 1), 1, -1])
        rows = [{"_id": 1}, {"_id": 2, "v": "text"}, {"_id": 3, "v": True}]
        result = pipeline(rows, [{"$group": {"_id": None, "mean": {"$avg": "$v"},
                                             "total": {"$sum": "$v"}}}], set())
        check([{"_id": None, "mean": None, "total": 0}], result, {})

    def test_underdetermined_windows_and_frequency_ties(self):
        rows = [{"_id": 1}, {"_id": 2}]
        for stages in ([{"$group": {"_id": "$_id"}}, {"$limit": 1}],
                       [{"$sortByCount": "$_id"}], [{"$count": "bad.name"}]):
            with self.assertRaises(Unsupported):
                pipeline(rows, stages, set())
