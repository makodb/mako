import unittest

from mongo80 import object_cases as cases
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure, MISSING, value
from mongo80.terms import Long, Unsupported, Violation, check


class ObjectExpressionTests(unittest.TestCase):
    def test_dotted_and_dollar_keys_do_not_traverse(self):
        rows = cases.samples()
        first = pipeline(rows, cases.special(), set())[0]
        self.assertEqual(first["dotted"], 4)
        self.assertEqual(first["prefixed"], 3)
        self.assertEqual(first["changed"], {"a": {"b": 1}, "a.b": 10, "$tag": 3})
        self.assertEqual(first["removed"], {"a": {"b": 1}, "a.b": 4})
        self.assertNotIn("$tag", rows[0]["obj"])
        with self.assertRaises(Violation):
            check(first, {**first, "dotted": 1}, {})

    def test_missing_field_and_missing_object_are_distinct(self):
        expr = {"$getField": {"input": "$x", "field": "none"}}
        self.assertIsNone(value(expr, {}, set()))
        self.assertIsNone(value(expr, {"x": None}, set()))
        self.assertIs(value(expr, {"x": {}}, set()), MISSING)
        with self.assertRaises(ExpressionFailure):
            value(expr, {"x": 3}, set())
        first, *rest = pipeline(cases.samples(), cases.fields(), set())
        self.assertEqual(first["removed"], first["equivalent"])
        self.assertNotIn("selected", rest[-1])

    def test_pair_roundtrip_and_overwrite(self):
        source = cases.samples()
        rows = pipeline(source, cases.conversion(), set())
        for row, before in zip(rows, source):
            self.assertEqual(row["restored"], before["obj"])
            self.assertEqual(row["fromPairs"], {"key": 9, "other": None})
            self.assertEqual(row["fromDocuments"], {"a": [3]})
        self.assertEqual(rows[0]["pairs"][1], {"k": "child", "v": {"k": 2}})
        self.assertEqual(rows[-1]["pairs"], [])

    def test_absent_key_missing_input_and_malformed_input_have_independent_obligations(self):
        samples = {p.name: p for p in cases.histories()}
        missing = samples["aggregate-missing_object"].steps[1]
        self.assertIn("object.missing_input", missing.rules)
        self.assertNotIn("object.missing_input", samples["aggregate-explicit_null_object"].steps[1].rules)
        invalid = samples["aggregate-invalid_object_fields"].steps[1]
        self.assertIn("object.read_type", invalid.rules)
        with self.assertRaises(Violation):
            check(invalid.expect, {"ok": 1, "cursor": {"firstBatch": []}}, {})
        for step in samples["aggregate-invalid_object_mutations"].steps[1:-1]:
            self.assertNotIn("object.read_type", step.rules)
            self.assertIn("expr.setfield" if "expr.setfield" in step.rules else "expr.unsetfield", step.rules)

    def test_expression_and_accumulator_merge_have_distinct_rules(self):
        rules = set()
        out = value({"$mergeObjects": [{"v": 1}, None, {"v": None}]}, {}, rules)
        self.assertEqual(out, {"v": None})
        self.assertIn("expr.mergeobjects", rules)
        self.assertNotIn("acc.mergeobjects", rules)
        rows = [{"_id": 1, "v": {"v": 1}}, {"_id": 2, "v": {"v": 2}}]
        group = {"$group": {"_id": None, "merged": {"$mergeObjects": "$v"}}}
        with self.assertRaises(Unsupported):
            pipeline(rows, [group], set())
        for order, answer in [(1, 2), (-1, 1)]:
            rules = set()
            result = pipeline(rows, [{"$sort": {"_id": order}}, group], rules)
            self.assertEqual(result, [{"_id": None, "merged": {"v": answer}}])
            self.assertIn("acc.mergeobjects", rules)
            self.assertNotIn("expr.mergeobjects", rules)

    def test_type_of_array_and_boolean_is_not_numeric(self):
        for v, alias, numeric in (([], "array", False), ([1], "array", False),
                                  (True, "bool", False), ("2", "string", False),
                                  (None, "null", False), (Long(1), "long", True),
                                  (1, "int", True), (1.0, "double", True)):
            self.assertEqual(value({"$type": "$v"}, {"v": v}, set()), alias)
            self.assertIs(value({"$isNumber": "$v"}, {"v": v}, set()), numeric)
        self.assertEqual(value({"$type": "$v"}, {}, set()), "missing")
