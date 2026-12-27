import unittest

import contract
from mongo80 import text_cases
from mongo80.expressions import ExpressionFailure, value
from mongo80.statistics import encoded_size, octets
from mongo80.terms import Binary, Long, Millis, ObjectId, Unsupported, Violation, check


class TextUnitTests(unittest.TestCase):
    def test_byte_and_scalar_positions_differ_without_normalization(self):
        row = {"v": "aé界🚀e\u0301z"}
        def evaluate(op, arg):
            return value({"$" + op: arg}, row, set())

        self.assertEqual(evaluate("strLenCP", "$v"), 7)
        self.assertEqual(evaluate("strLenBytes", "$v"), 14)
        self.assertEqual(evaluate("indexOfBytes", ["$v", "z"]), 13)
        self.assertEqual(evaluate("indexOfCP", ["$v", "z"]), 6)
        self.assertEqual(evaluate("indexOfBytes", ["$v", "é", 3]), -1)
        self.assertEqual(evaluate("indexOfCP", ["$v", "é", 2]), -1)
        self.assertEqual(evaluate("substrCP", ["$v", 3, 1]), "🚀")
        self.assertEqual(evaluate("substrBytes", ["$v", 6, 4.0]), "🚀")
        self.assertEqual(evaluate("substrCP", ["$v", 5, 1]), "\u0301")

    def test_every_multibyte_continuation_is_an_invalid_cut(self):
        text = "é界🚀"
        for lo in range(11):
            for hi in range(lo, 11):
                with self.subTest(lo=lo, hi=hi):
                    expr = {"$substrBytes": [text, lo, hi - lo]}
                    if {lo, hi} & {1, 3, 4, 6, 7, 8}:
                        with self.assertRaisesRegex(ExpressionFailure, "text.boundary"):
                            value(expr, {}, set())
                    else:
                        self.assertEqual(value(expr, {}, set()), text.encode()[lo:hi].decode())

    def test_null_and_absence_depend_on_the_operation(self):
        for row in ({}, {"v": None}):
            for unit in ("Bytes", "CP"):
                self.assertIsNone(value({"$indexOf" + unit: ["$v", "x"]}, row, set()))
                self.assertEqual(value({"$substr" + unit: ["$v", 0, 1]}, row, set()), "")
                with self.assertRaisesRegex(ExpressionFailure, "text.length"):
                    value({"$strLen" + unit: "$v"}, row, set())
        for op in ("$bsonSize", "$binarySize"):
            self.assertIsNone(value({op: None}, {}, set()))
            with self.assertRaises(Unsupported):
                value({op: "$v"}, {}, set())

    def test_content_lengths_exclude_bson_overhead(self):
        data = Binary(b"\x00\xff")
        self.assertEqual(value({"$binarySize": "$v"}, {"v": data}, set()), 2)
        self.assertEqual(value({"$binarySize": "é"}, {}, set()), 2)
        self.assertEqual(encoded_size({"x": data}), 15)
        self.assertEqual(encoded_size({"x": "é"}), 15)
        self.assertEqual(encoded_size({"x": {}}), 13)
        self.assertEqual(encoded_size({"x": [1, 2, 3]}), 34)
        self.assertEqual(encoded_size({"x": [None] * 12}), 51)
        for field, width in ((None, 0), (True, 1), (False, 1), (1, 4), (Long(1), 8), (1.0, 8),
                             (ObjectId(bytes(12)), 12), (Millis(5), 8)):
            self.assertEqual(encoded_size({"f": field}), 8 + width)
        for other in (Binary(b"v", 2), 2**31, ObjectId(b""), object()):
            with self.assertRaises(Unsupported):
                encoded_size({"nested": [other]})
        with self.assertRaises(Unsupported):
            octets({"a": []})

    def test_search_and_legacy_bounds(self):
        for op in ("$indexOfBytes", "$indexOfCP"):
            for rest, expected in (([], 1), ([2], 4), ([2, 3], -1), ([7, 1], -1), ([10], -1)):
                self.assertEqual(value({op: ["abcabc", "bc", *rest]}, {}, set()), expected)
            with self.assertRaises(ExpressionFailure):
                value({op: ["a", None]}, {}, set())
            self.assertEqual(value({op: ["abc", ""]}, {}, set()), 0)
        for start, count, expected in ((2, -1, "cdef"), (2, 1, "c")):
            self.assertEqual(value({"$substr": ["abcdef", start, count]}, {}, set()), expected)
        with self.assertRaises(Unsupported):
            value({"$substr": ["界", 0, 1]}, {}, set())

    def test_negative_bound_rejects_the_documented_example_result(self):
        attempt = text_cases.dispute().steps[1]
        self.assertEqual(attempt.review.rule, "text.negative_example")
        check(attempt.expect, {"ok": 0, "code": 40097, "errmsg": "negative start"}, {})
        with self.assertRaises(Violation):
            check(attempt.expect, {"ok": 0, "code": 40096, "errmsg": "wrong type"}, {})
        def reply(result):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "contract.agg_negative_byte_start",
                                        "firstBatch": [{"_id": 1, "result": result}]}}
        check(attempt.review.expect, reply(-1), {})
        with self.assertRaises(Violation):
            check(attempt.expect, reply(-1), {})
        for invalid in (0, 2, None):
            with self.assertRaises(Violation):
                check(attempt.review.expect, reply(invalid), {})
        with self.assertRaises(ExpressionFailure):
            value({"$indexOfBytes": ["abc", "b", -1]}, {}, set())

    def test_negative_start_and_input_rejections_are_independent(self):
        for name in ("$substr", "$substrBytes"):
            with self.assertRaisesRegex(ExpressionFailure, "text.invalid_start"):
                value({name: ["abc", -1, 1]}, {}, set())
            self.assertEqual(value({name: ["abcd", 1.9, 2.9]}, {}, set()), "bc")
            self.assertEqual(value({name: ["abcd", 2, -5]}, {}, set()), "cd")
        for name in ("$substrBytes", "$substrCP"):
            for operand, result in ((10, "10"), (Long(-1234), "-1234"), (Millis(0), "1970-01-01T00:00:00.000Z")):
                self.assertEqual(value({name: ["$x", 0, 1000]}, {"x": operand}, set()), result)
            for operand in ({}, []):
                with self.assertRaisesRegex(ExpressionFailure, "text.structured"):
                    value({name: ["$x", 0, 1]}, {"x": operand}, set())
            for operand in (True, 1.5, Millis(1)):
                with self.assertRaises(Unsupported):
                    value({name: ["$x", 0, 1]}, {"x": operand}, set())

    def test_codepoint_offset_and_count_failures_have_distinct_codes(self):
        for start, length, code in (("a", 1, 34450), (1.5, 1, 34451), (0, "a", 34452),
                                    (0, 1.5, 34453), (1, -1, 34454), (-1, 1, 34455)):
            with self.assertRaises(ExpressionFailure) as caught:
                value({"$substrCP": ["abc", start, length]}, {}, set())
            self.assertEqual(caught.exception.code, code)
        h = next(h for h in text_cases.histories() if h.name == "aggregate-ascii_negative_start")
        old = {"ok": 1, "cursor": {"ns": "contract.agg_ascii_negative_start", "id": Long(0),
                                    "firstBatch": [{"_id": 1, "none": ""}]}}
        check(h.steps[1].review.expect, old, {})
        with self.assertRaises(Violation):
            check(h.steps[1].expect, old, {})

    def test_c_projection_preserves_boundaries_across_getmore(self):
        history, = (p for p in text_cases.clients() if p.name == "driver-unicode")
        length_call = history.steps[1]
        events = length_call.expect.fields["events"]
        self.assertEqual([e["name"] for e in events], ["aggregate", "getMore", "getMore"])
        rows = length_call.expect.fields["rows"]
        self.assertEqual(len(rows), 5)
        self.assertEqual((rows[0]["points"], rows[0]["octets"]), (6, 13))
        self.assertEqual(rows[-1]["binary"], 6)
