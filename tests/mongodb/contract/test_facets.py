from copy import deepcopy
import unittest

import contract
from mongo80 import aggregation
from mongo80.facet_cases import branches, numbered, ordered, samples
from mongo80.terms import Bag, Long, Unsupported, Violation, check


class FacetTests(unittest.TestCase):
    def test_expansion_keeps_occurrences_nulls_and_original_positions(self):
        rows = samples()
        before = deepcopy(rows)
        result = aggregation.unwind(rows, {"path": "$items", "includeArrayIndex": "pos",
                                             "preserveNullAndEmptyArrays": True}, set())
        self.assertEqual(rows, before)
        self.assertEqual([r["_id"] for r in result], [1, 1, 1, 2, 3, 4, 5, 6, 6])
        self.assertEqual([r["items"] for r in result[:3]], [2, 3, 2])
        self.assertNotIn("items", result[3])
        self.assertIsNone(result[4]["items"])
        self.assertEqual(result[5]["items"], "one")
        self.assertNotIn("items", result[6])
        self.assertIsNone(result[7]["items"])
        self.assertEqual(result[8]["items"], [1, 2])
        check([r["pos"] for r in result], [Long(0), Long(1), Long(2), None, None, None, None, Long(0), Long(1)], {})
        with self.assertRaises(Violation):
            check(result[0], {**result[0], "pos": 0}, {})
        result[-1]["items"].append(0)
        self.assertEqual(rows, before)

    def test_paths_preserve_siblings_even_when_removing_empty_arrays(self):
        steps = {p.name: p.steps for p in contract.compile_plans("facet")}["aggregate-nested"]
        rows = steps[1].expect.fields["cursor"].fields["firstBatch"]
        self.assertIsInstance(rows, Bag)
        check(rows, [{"_id": 2, "idx": None, "info": {"v": 5}}, {"_id": 5, "idx": None},
                     {"_id": 1, "info": {"v": 3, "a": 6}, "idx": Long(1)},
                     {"_id": 4, "info": {"v": 5}, "idx": None},
                     {"_id": 3, "info": {"a": None}, "idx": None},
                     {"_id": 1, "info": {"v": 3, "a": 5}, "idx": Long(0)}], {})

    def test_explicit_sort_needs_unique_tuple_not_just_id(self):
        rows = aggregation.pipeline(ordered(), numbered(), set())
        self.assertEqual([(r["_id"], r["i"]) for r in rows], [(1, 2), (1, 1), (1, 0), (2, 1), (2, 0)])
        with self.assertRaises(Unsupported):
            aggregation.pipeline(ordered(), [{"$unwind": "$items"}, {"$sort": {"_id": 1}}], set())

    def test_branches_share_input_and_do_not_share_mutations(self):
        docs = samples()
        [result] = aggregation.pipeline(docs, branches(), set())
        self.assertEqual(result["small"], [{"_id": 1, "key": 4}, {"_id": 2, "key": 4}])
        self.assertEqual(result["all"], [{"n": 6}])
        self.assertEqual(result["expanded"], [{"n": 9}])
        self.assertEqual(result["missing"], [])
        check(result["groups"], [{"_id": i, "n": n} for i, n in ((3, 3), (5, 1), (4, 2))], {})
        [empty] = aggregation.pipeline([], branches(), set())
        self.assertEqual(empty, {k: [] for k in result})
        [slices] = aggregation.pipeline(ordered(), [{"$facet": {
            "a": [{"$unwind": "$items"}, {"$count": "n"}], "b": [{"$count": "n"}]}}], set())
        self.assertEqual(slices, {"a": [{"n": 5}], "b": [{"n": 2}]})

    def test_domain_stops_on_invalid_operands_and_hidden_stage_errors(self):
        for arg in ("items", "$$items", {}, {"path": "$items", "includeArrayIndex": "key"},
                    {"path": "$items", "preserveNullAndEmptyArrays": 1}):
            with self.assertRaises(Unsupported):
                aggregation.unwind(samples(), arg, set())
        with self.assertRaises(Unsupported):
            aggregation.pipeline([], [{"$facet": {"x": [{"$out": "target"}]}}], set())
        [plan] = [p for p in contract.compile_plans("facet") if p.name == "aggregate-facet-forbidden"]
        self.assertEqual(sum("facet.forbidden" in s.rules for s in plan.steps), 5)
        for step in plan.steps:
            if step.command == "listCollections":
                self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], [])
