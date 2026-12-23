import unittest

import contract
from mongo80 import conversion_cases as cases
from mongo80.decimal128 import parse
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Binary, Long, Millis, ObjectId, Unsupported, Violation, check


def cast(x, target, **opts):
    return value(cases.conversion(target, **opts), {"v": x}, set())


class ConversionTests(unittest.TestCase):
    def test_int32_range_precedes_double_truncation_and_follows_decimal_truncation(self):
        for n in (-2**31, 2**31 - 1):
            outside = n + (0.5 if n > 0 else -0.5)
            rules = set()
            self.assertIsNone(value(cases.conversion("int", onError=None), {"v": outside}, rules))
            self.assertTrue({"convert.double_bounds", "convert.fallback"} <= rules)
            with self.assertRaises(ExpressionFailure) as caught:
                cast(outside, "int")
            self.assertEqual(caught.exception.code, 241)
            check(n, cast(float(n), 16, onError=None), {})
            rules.clear()
            converted = value(cases.conversion("int", onError=None), {"v": parse(str(n) + ".99")}, rules)
            check(n, converted, {})
            self.assertIn("convert.decimal_edge", rules)
            self.assertNotIn("convert.fallback", rules)
        for n in (-2147483649.0, 2147483648.0):
            self.assertIsNone(cast(n, 16, onError=None))

    def test_both_integer_widths_enforce_range_after_truncation(self):
        for kind, width, code, cls in (("int", 32, 16, int), ("long", 64, 18, Long)):
            limit = 1 << (width - 1)
            for n in (-limit, -1, 0, 1, limit-1):
                for source in (str(n), parse(str(n) + ".75")):
                    output = cast(source, kind)
                    self.assertIs(type(output), cls)
                    self.assertEqual(output, n)
            for bad in (str(-limit-1), str(limit), parse(str(limit) + ".1"), "5.0", "0x6400", "oops"):
                with self.assertRaisesRegex(ExpressionFailure, "convert.error"):
                    cast(bad, code)
                self.assertEqual(cast(bad, code, onError="X"), "X")
            for source, integer in ((-7.875, -7), (-0.75, 0), (True, 1), (False, 0)):
                check(cls(integer), cast(source, code), {})

    def test_error_and_absence_have_distinct_lazy_fallbacks(self):
        spec = cases.conversion("int", onNull="$alt", onError={"bad": "$alt"})
        for row, result in (({"v": "6"}, 6), ({"v": None}, "nil"), ({}, "nil"), ({"v": []}, {"bad": "nil"})):
            self.assertEqual(value(spec, {"alt": "nil", **row}, set()), result)
        fail = {"$toLong": "bad"}
        self.assertEqual(cast("4", 16, onError=fail, onNull=fail), 4)
        with self.assertRaises(ExpressionFailure):
            cast(None, 16, onError=0, onNull=fail)
        with self.assertRaises(ExpressionFailure):
            value(cases.conversion(16, path=fail, onError=0), {}, set())
        for unsupported in (cases.conversion("int", onError=0, format="unused"),
                            cases.conversion("other", onError=0),
                            cases.conversion("double", onError=0)):
            with self.assertRaises(Unsupported):
                value(unsupported, {"v": "0.1"}, set())

    def test_type_tags_survive_numeric_target_expressions(self):
        for code, expected in ((1, 1.0), (16, 1), (18, Long(1)), (8, True), (19, parse("1")), (2, "1")):
            expr = cases.conversion("$target")
            result = value(expr, {"target": code, "v": "1"}, set())
            check(expected, result, {})
            with self.assertRaises(Violation):
                check(1 if type(expected) is not int else Long(1), result, {})

    def test_boolean_conversion_is_independent_of_host_truthiness(self):
        for text in ("", "false", "0", "False", "NaN"):
            self.assertIs(cast(text, "bool"), True)
        for obj in ([], {}, Millis(0), Binary(b""), parse("0.00001")):
            self.assertIs(cast(obj, "bool"), True)
        for n in (False, 0, -0.0, Long(0), parse("-0.00")):
            self.assertIs(cast(n, "bool"), False)
        self.assertIsNone(cast(None, "bool"))

    def test_double_and_decimal_examples_preserve_precision(self):
        self.assertEqual(cast(2.5, "decimal"), parse("2.50000000000000"))
        self.assertEqual(cast(parse("-2.500"), "string"), "-2.500")
        self.assertEqual(cast("2.50", "decimal"), parse("2.50"))
        self.assertEqual(cast(Millis(-1001), "decimal"), parse("-1001"))
        self.assertEqual(cast(Millis(-1001), 18), Long(-1001))
        self.assertEqual(cast(parse("-0.125"), "double"), -0.125)
        with self.assertRaises(Unsupported):
            cast(1.25, "decimal", onError=0)

    def test_identifier_requires_exactly_24_hex_digits(self):
        text = "5ab9cbfa31c2ab715d42129e"
        oid = cast(text.upper(), 7)
        self.assertEqual(oid, ObjectId(bytes.fromhex(text)))
        self.assertEqual(cast(oid, "string"), text)
        for malformed in (text[:-1], text + "0", text[:-1] + "g", " " + text[1:]):
            with self.assertRaises(ExpressionFailure):
                cast(malformed, "objectId")
