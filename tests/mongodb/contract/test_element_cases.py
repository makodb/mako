import unittest

import element_fixtures as fixtures
import sources
from mongo80 import element_cases, projection, writes
from mongo80.terms import Unsupported, Violation, check


class ElementProjectionTests(unittest.TestCase):
    def test_only_literal_examples_are_admitted(self):
        sample = "{$elemMatch: {}}, {x: [1, 2]}, {}"
        self.assertEqual(fixtures.example(sample), ({"$elemMatch": {}}, {"x": [1, 2]}, {}))
        for invalid in ("{}, {x: call()}, {}", "{}, {x: 1, x: 2}, {}",
                        "{}, {x: new DBRef('c', 's', name())}, {}", "{}, {}"):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                fixtures.example(invalid)
        with self.assertRaises(ValueError):
            list(fixtures.extract({fixtures.PATH: "testSingleDocument(" + sample + ");"}))

    def test_predictions_checked_against_all_release_outputs(self):
        cases = sources.rows("element_cases")
        self.assertEqual([item["case"] for item in cases], list(range(1, 32)))
        args = list(element_cases.examples(cases))
        self.assertEqual(len(args), 32)
        with self.assertRaises(Violation):
            list(element_cases.examples([{**cases[0], "expected": {"x": [{"a": -6}]}}]))

    def test_empty_object_disjunction_and_absent_fields(self):
        for cond in ({}, {"$or": [{}, {}]}):
            spec = {"x": {"$elemMatch": cond}, "s": 1, "_id": 0}
            rows = [{"s": 4, "x": [3, "s", [2], {"a": 3}]}, {"s": 5, "x": {"a": 3}}, {"s": 6}]
            actual = projection.apply(rows, spec, {}, set())
            check(actual, [{"s": 4, "x": [[2]]}, {"s": 5}, {"s": 6}], {})
            for wrong in ({"x": [[2]], "s": 4}, {"s": 4, "x": [3]}, {"s": 4, "x": [2]}):
                with self.assertRaises(Violation):
                    check(actual[0], wrong, {})

    def test_reference_fields_must_remain_ordered(self):
        ref = {"$ref": "c", "$id": "a", "$db": "d"}
        wrong = dict(reversed(list(ref.items())))
        writes.validate({"x": [ref]}, stored=True)
        for item in (ref, {"x": [wrong]}, {"x": [{**ref, "$id": 1}]}):
            with self.assertRaises(Unsupported):
                writes.validate(item, stored=True)
        for key, value in ref.items():
            pattern, = projection.apply([{"x": [ref]}], {"x": {"$elemMatch": {key: value}}}, {}, set())
            check(pattern, {"x": [ref]}, {})
            with self.assertRaises(Violation):
                check(pattern, {"x": [wrong]}, {})

    def test_projected_cursor_retains_entire_first_match(self):
        args, = element_cases.examples([])
        wire = element_cases.trial(*args, False)
        for i, batch, b in ((1, "firstBatch", 2), (2, "nextBatch", 3)):
            pattern = wire.steps[i].expect.fields["cursor"].fields[batch]
            check(pattern, [{"_id": i - 1, "x": [{"a": 1, "b": b}]}], {})
            with self.assertRaises(Violation):
                check(pattern, [{"_id": i - 1, "x": [{"a": 1}]}], {})
