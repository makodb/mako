import unittest

import contract
from mongo80.accumulators import total
from mongo80.aggregation import pipeline
from mongo80.terms import Bag, Long, Unsupported, Violation, check


class AggregationTests(unittest.TestCase):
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
        with self.assertRaises(Unsupported):
            total([Long(2**63 - 1), 1])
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
