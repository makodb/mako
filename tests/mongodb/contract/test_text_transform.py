import unittest

import contract
from mongo80 import aggregation, text_transform, text_transform_cases as cases
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Long, Unsupported, Violation, check


def evaluate(expr, **row):
    return value(expr, row, set())


class TransformationTests(unittest.TestCase):
    def test_case_is_defined_for_ascii_only(self):
        for word in ("", "abc", "ABC", "kLe", "9.20"):
            self.assertEqual(evaluate({"$toLower": ["$v"]}, v=word), word.lower())
            self.assertEqual(evaluate({"$toUpper": "$v"}, v=word), word.upper())
        for op in ("$toLower", "$toUpper"):
            self.assertEqual(evaluate({op: None}), "")
            with self.assertRaises(Unsupported):
                evaluate({op: "é"})
        for other, sign in (("z", -1), ("EMIT", 0), ("e", 1)):
            self.assertEqual(evaluate({"$strcasecmp": ["emit", other]}), sign)

    def test_nullable_concat_and_split_preserve_the_field_and_reject_wrong_types(self):
        for row in ({}, {"x": None}):
            self.assertIsNone(evaluate({"$concat": ["a", "$x", "b"]}, **row))
        self.assertEqual(evaluate({"$split": ["界::ab::::", "::"]}), ["界", "ab", "", ""])
        self.assertEqual(evaluate({"$split": ["café", "e"]}), ["café"])
        for item in (None, "$absent"):
            for pair in ([item, "a"], ["a", item]):
                self.assertIsNone(evaluate({"$split": pair}))
        for pair, code in (([7, "a"], 40085), (["a", 7], 40086), (["abc", ""], 40087)):
            with self.assertRaises(ExpressionFailure) as caught:
                evaluate({"$split": pair})
            self.assertEqual(caught.exception.code, code)

    def test_replace_ignores_normalization_and_cannot_evaluate_an_unmodeled_nested_comparison(self):
        data = [{"_id": 1, "v": "caféCafecafe\u0301café"}]
        expected = [{"_id": 1, "first": "☕Cafecafe\u0301café", "every": "☕Cafecafe\u0301☕"}]
        def project(**kwargs):
            return aggregation.pipeline(data, cases.substitutions(**kwargs), set(), mode=cases.french())
        self.assertEqual(project(), expected)
        with self.assertRaises(Unsupported):
            project(find={"$cond": [{"$eq": ["café", "Cafe"]}, "café", "cafe"]})
        self.assertEqual(data[0]["v"], "caféCafecafe\u0301café")

    def test_each_nullable_argument_has_a_separate_replacement_obligation(self):
        arg = {"input": "x", "find": "x", "replacement": "y"}
        for op in ("$replaceOne", "$replaceAll"):
            for key in arg:
                self.assertIsNone(evaluate({op: {**arg, key: None}}))
                with self.assertRaisesRegex(ExpressionFailure, "text.replace_type"):
                    evaluate({op: {**arg, key: 73}})
            for key in ("input", "find"):
                self.assertIsNone(evaluate({op: {**arg, key: "$absent"}}))
            with self.assertRaises(Unsupported):
                evaluate({op: {**arg, "replacement": "$absent"}})

    def test_default_set_is_explicit_and_custom_chars_replace_it(self):
        points = {0, 32, 9, 10, 11, 12, 13, 160, 5760, *range(8192, 8203)}
        self.assertEqual({ord(ch) for ch in text_transform.WHITESPACE}, points)
        whitespace = "".join(chr(i) for i in sorted(points))
        text = whitespace + "\u2028\u200b" + whitespace
        self.assertEqual(evaluate({"$trim": {"input": text}}), "\u2028\u200b")
        for op, result in (("$ltrim", " a 🚀"), ("$rtrim", "é🚀 a "), ("$trim", " a ")):
            self.assertEqual(evaluate({op: {"input": "é🚀 a 🚀", "chars": "🚀éé"}}), result)
            self.assertEqual(evaluate({op: {"input": text, "chars": ""}}), text)

    def test_limits_share_an_ascii_boundary_and_the_unit_probe_is_exact(self):
        for op in text_transform.TRIM:
            self.assertEqual(evaluate({op: {"input": "xx", "chars": "x" * 4096}}), "")
            with self.assertRaisesRegex(ExpressionFailure, "text.trim_length"):
                evaluate({op: {"input": "xx", "chars": "x" * 4097}})
            self.assertEqual(evaluate({op: {"input": "é", "chars": "é" * 2048}}), "")
            with self.assertRaisesRegex(ExpressionFailure, "text.trim_unit"):
                evaluate({op: {"input": "abc", "chars": "界" * 2000}})
        step = cases.trim_probe().steps[1]
        check(step.expect, {"ok": 0, "code": 12066800, "errmsg": "trim set too long"}, {})
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 0, "code": 2, "errmsg": "some error"}, {})
        with self.assertRaises(Violation):
            check(step.review.expect, {"ok": 0}, {})
        def reply(v):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "contract.agg_trim_units",
                                        "firstBatch": [{"_id": 1, "result": v}]}}
        with self.assertRaises(Violation):
            check(step.expect, reply("a"), {})
        check(step.review.expect, reply("a"), {})
        for wrong in ("", "éaé", "éa", None):
            with self.assertRaises(Violation):
                check(step.review.expect, reply(wrong), {})

    def test_pipeline_write_checks_the_exact_new_labels(self):
        final = next(h for h in cases.histories() if h.name == "transform-write").steps[-1]
        rows = [{"_id": 1, "v": "  p:q  ", "tag": "id/P-Q"}, {"_id": 2, "v": "r:s:t\n", "tag": "id/R-S-T"}]
        reply = {"ok": 1, "cursor": {"id": Long(0), "ns": "contract.tags", "firstBatch": rows}}
        check(final.expect, reply, {})
        rows[1]["tag"] = "id/R-S:T"
        with self.assertRaises(Violation):
            check(final.expect, reply, {})
