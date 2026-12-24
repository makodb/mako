from dataclasses import replace
from math import inf, isnan
import unittest

import contract
import run
from mongo80 import conversion_cases as cases, operator_trials, stable_client
from mongo80.decimal128 import NAN, SIGN, parse
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Binary, Decimal128, Long, Millis, ObjectId, Unsupported, Violation, check


def cast(x, target, **opts):
    return value(cases.conversion(target, **opts), {"v": x}, set())


class ConversionTests(unittest.TestCase):
    def test_nonfinite_types_preserve_identity_and_signed_infinity(self):
        for tag, n in cases.nonfinite_values():
            kind = "double" if type(n) is float else "decimal"
            negative = tag.endswith("_minus") or tag == "minus"
            label = "NaN" if "nan" in tag else "-Infinity" if negative else "Infinity"
            self.assertIs(cast(n, "bool"), True)
            check(n, cast(n, kind), {})
            self.assertEqual(cast(n, "string"), label)
            if "nan" in tag:
                self.assertTrue(isnan(cast(n, 1)))
                self.assertEqual(cast(n, 19).bits, NAN | (SIGN if tag == "decimal_neg_nan" else 0))
            else:
                check(-inf if negative else inf, cast(n, 1), {})
                check(parse(label), cast(n, 19), {})
                with self.assertRaises(Violation):
                    check(cast(n, 19), cast(n, 1), {})

    def test_nonfinite_text_is_distinct_from_bson_parsing_and_ordinary_strings(self):
        for row in cases.floating_text():
            token = row["v"]
            decimal = cast(token, "decimal", onError="wrong")
            binary = cast(token, "double", onError="wrong")
            self.assertIs(type(decimal), Decimal128)
            self.assertIs(type(binary), float)
            self.assertIs(cast(token, "bool"), True)
            self.assertEqual(cast(token, "string"), token)
            if "nan" in token.lower():
                self.assertTrue(isnan(binary))
                self.assertEqual(decimal.bits, NAN | (SIGN if token.startswith("-") else 0))
            else:
                self.assertEqual(binary, -inf if token.startswith("-") else inf)
                self.assertEqual(decimal, parse(token))
        self.assertEqual(parse("-NaN").bits, NAN)
        for invalid in (" nan", "+-INF", "Infinity ", "nan(7)", "snan", "nAn\0"):
            for kind in ("double", "decimal"):
                with self.assertRaises(Unsupported):
                    cast(invalid, kind, onError="invalid")

    def test_nonfinite_integer_and_date_failures_keep_null_paths_distinct(self):
        for kind in ("int", "long", "date"):
            expr = cases.conversion(kind, onError="invalid", onNull="absent")
            for _, n in cases.nonfinite_values():
                rules = set()
                self.assertEqual(value(expr, {"v": n}, rules), "invalid")
                self.assertTrue({"convert.nonfinite_error", "convert.fallback"} <= rules)
                with self.assertRaises(ExpressionFailure) as caught:
                    cast(n, kind, onNull="absent")
                self.assertEqual(caught.exception.code, 241)
            for row in ({"v": None}, {}):
                self.assertEqual(value(expr, row, set()), "absent")

    def test_each_nonfinite_rejection_preserves_a_valid_control_and_final_read(self):
        raw = list(cases.nonfinite_trials(driver=False))
        clients = [operator_trials.monitored(h) for h in cases.nonfinite_trials(driver=True)]
        self.assertEqual(len(raw), 42)
        for plan, client in zip(raw, clients, strict=True):
            insert, control, error, read = plan.steps
            self.assertEqual([s.command for s in plan.steps], ["insert", "aggregate", "aggregate", "find"])
            self.assertIn("cursor", control.expect.fields)
            self.assertIn("convert.nonfinite_error", error.rules)
            self.assertEqual(error.expect.fields["code"], 241)
            self.assertEqual(client.steps[2].subject, error.subject)
            self.assertEqual(client.steps[2].expect.fields["error"].fields["code"], 241)
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], insert.request["documents"])
            for wrong in ({"ok": 0, "code": 14, "errmsg": "wrong"}, {"ok": 1, "code": 241, "errmsg": "wrong"}):
                with self.assertRaises(Violation):
                    check(error.expect, wrong, {})

    def test_spelling_comparison_cannot_hide_primary_failure_or_mutate_later_read(self):
        raw = cases.words_comparison(driver=False)
        client = next(stable_client.ordinary([cases.words_comparison(driver=True)]))
        for plan in (raw, client):
            self.assertEqual([i for i in range(1, 4) if run.independent_tail(plan, i)], [2])
            bad = replace(plan, steps=plan.steps[:-1] + plan.steps[:1])
            self.assertFalse(run.independent_tail(bad, 2))
        cursor = raw.steps[1].expect.fields["cursor"]
        predicted = cursor.fields["firstBatch"]
        other = raw.steps[1].review.expect.fields["cursor"].fields["firstBatch"]
        self.assertTrue(all(r["binary"] == r["decimal"] == "outside" for r in other))
        self.assertTrue(all(type(r["binary"]) is float and type(r["decimal"]) is Decimal128 for r in predicted))
        self.assertEqual(client.steps[1].review.expect.fields["rows"], other)
        self.assertEqual(raw.steps[1].review.rule, "convert.numeric_spelling")
        self.assertEqual(client.steps[1].review.rule, "client.numeric_spelling")

    def test_rounding_modes_diverge_only_on_the_probe_row(self):
        raw = list(cases.decimal_comparisons(driver=False))
        clients = list(stable_client.ordinary(cases.decimal_comparisons(driver=True)))
        self.assertEqual(len(raw), 6)
        for wire, client in zip(raw, clients, strict=True):
            for plan in (wire, client):
                self.assertEqual([i for i in range(1, 4) if run.independent_tail(plan, i)], [2])
                altered = replace(plan, steps=(*plan.steps[:-1], plan.steps[0]))
                self.assertFalse(run.independent_tail(altered, 2))
            event, cursor = wire.steps[1], client.steps[1]
            self.assertEqual(event.review.rule, "convert.truncate_decimal")
            self.assertEqual(cursor.review.rule, "client.truncate_decimal")
            even = event.expect.fields["cursor"].fields["firstBatch"]
            zero = event.review.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(even, cursor.expect.fields["rows"])
            self.assertEqual(zero, cursor.review.expect.fields["rows"])
            self.assertEqual(even[:-1], zero[:-1])
            self.assertEqual(len(even), 4)
            with self.assertRaises(Violation):
                check(even, zero, {})
            with self.assertRaises(Violation):
                check(zero, even, {})
            sign = "-" if wire.name.endswith("_minus") else ""
            before, after = (("1", "2") if "half" in wire.name else
                             ("9", "10") if "carry" in wire.name else ("0", "1"))
            for result, ending in ((zero, before), (even, after)):
                expected = parse(sign + "1." + ending.zfill(33))
                for form in ("short", "named", "numeric"):
                    self.assertEqual(result[-1][form], expected)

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
                value(unsupported, {"v": "1e-310"}, set())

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
        self.assertEqual(cast(1.25, "decimal", onError=0), parse("1.25000000000000"))

    def test_rounding_uses_the_original_ratio_and_carries_into_the_next_exponent(self):
        self.assertEqual(cast(Long(2**53 + 1), 1), 2.0**53)
        self.assertEqual(cast(Long(2**53 + 3), 1), 2.0**53 + 4)
        self.assertEqual(cast(Long(2**63 - 1), 1), 2.0**63)
        for operand in (Long(0xf0000000000000f), Millis(0xf0000000000000f)):
            self.assertEqual(cast(operand, "double"), 0xf00000000000000)
        self.assertEqual(cast(parse("-2.015"), 1).hex(), (-2.015).hex())
        self.assertEqual(cast(parse("1.125000000000000000005"), 1), 1.125)
        self.assertEqual(cast("0.1", 1).hex(), "0x1.999999999999ap-4")
        self.assertEqual(cast("+5.0e42", 1), 5e42)
        self.assertEqual(cast("1.7976931348623157e308", 1).hex(), "0x1.fffffffffffffp+1023")
        self.assertEqual(cast("2.2250738585072014e-308", 1).hex(), "0x1.0000000000000p-1022")
        self.assertEqual(cast("1e-324", 1, onError=71), 71)
        for token in ("1e-310", "1e-323", "1e10000", "1" * 97, parse("1e-5900")):
            with self.assertRaises(Unsupported):
                cast(token, 1, onError="invalid")

    def test_exact_decimal_quantum_does_not_use_the_host_context(self):
        from decimal import localcontext, ROUND_FLOOR

        for value, expected in ((0.1, "0.100000000000000"), (-1.0, "-1.00000000000000"),
                                (123456789012344.5, "123456789012344"),
                                (123456789012345.5, "123456789012346"),
                                (2.0**1000, "1.07150860718627E+301"),
                                (2.0**-1022, "2.22507385850720E-308"),
                                ("10000000000000000000000000000000001", "1." + "0" * 33 + "E+34"),
                                ("1." + "0" * 33 + "5", "1." + "0" * 33),
                                ("-1." + "0" * 32 + "15", "-1." + "0" * 32 + "2"),
                                ("-0.0", "-0.0"), ("+0", "0"), ("1E-6176", "1E-6176")):
            with self.subTest(value=value), localcontext(prec=2, rounding=ROUND_FLOOR):
                self.assertEqual(cast(value, 19), parse(expected))
        self.assertNotEqual(cast(0.1, "decimal"), parse("0.1"))

    def test_rounding_and_range_are_target_specific(self):
        from mongo80.decimal128 import InvalidDecimal

        too_long = "1.1250000000000000000000000000000001"
        self.assertEqual(cast(too_long, 19), parse("1.125" + "0" * 30))
        with self.assertRaises(InvalidDecimal):
            parse(too_long)
        for token in ("-1E-1000", "1E309"):
            self.assertEqual(cast(token, 19), parse(token))
            self.assertEqual(cast(token, 1, onError=71), 71)
        for target, label, valid, invalid, rule in cases.finite_rejections():
            with self.subTest(target=target, case=label):
                self.assertIsNotNone(cast(valid, target))
                rules = set()
                expr = cases.conversion(target, onError=71, onNull=72)
                self.assertEqual(value(expr, {"v": invalid}, rules), 71)
                self.assertTrue({rule, "convert.fallback"} <= rules)
                self.assertEqual(value(expr, {}, set()), 72)
                with self.assertRaises(ExpressionFailure) as thrown:
                    cast(invalid, target)
                self.assertEqual(thrown.exception.code, 241)

    def test_each_finite_failure_has_a_typed_c_error_and_an_unchanged_source(self):
        raw = list(cases.finite_trials(driver=False))
        self.assertEqual(len(raw), 28)
        for plan, driver in zip(raw, cases.finite_trials(driver=True), strict=True):
            call = operator_trials.monitored(driver)
            insert, control, error, read = plan.steps
            self.assertEqual(call.steps[2].subject, error.subject)
            self.assertEqual(error.expect.fields["code"], 241)
            self.assertEqual(call.steps[2].expect.fields["error"].fields["code"], 241)
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], insert.request["documents"])
            self.assertEqual(len(control.expect.fields["cursor"].fields["firstBatch"]), 1)

    def test_identifier_requires_exactly_24_hex_digits(self):
        text = "5ab9cbfa31c2ab715d42129e"
        oid = cast(text.upper(), 7)
        self.assertEqual(oid, ObjectId(bytes.fromhex(text)))
        self.assertEqual(cast(oid, "string"), text)
        for malformed in (text[:-1], text + "0", text[:-1] + "g", " " + text[1:]):
            with self.assertRaises(ExpressionFailure):
                cast(malformed, "objectId")
