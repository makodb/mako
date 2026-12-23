import unittest

import contract
from mongo80 import binary_cases as cases
from mongo80.conversion_cases import conversion
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def convert(data, target, fmt, **options):
    return value(conversion(target, format=fmt, **options), {"v": data}, set())


class BinaryConversionTests(unittest.TestCase):
    def test_uuid_order_is_standard_for_all_target_forms(self):
        wanted = Binary(bytes.fromhex("00112233445566778899AABBCCDDEEFF"), 4)
        for target in (cases.UUID, {"type": 5, "subtype": 4}):
            check(wanted, convert(cases.STANDARD, target, "uuid"), {})
        check(wanted, value({"$toUUID": "$v"}, {"v": cases.STANDARD}, set()), {})
        for bad in (Binary(wanted.data, 3), Binary(wanted.data), Binary(wanted.data[::-1], 4)):
            with self.assertRaises(Violation):
                check(wanted, bad, {})
        self.assertEqual(convert(wanted, "string", "uuid"), cases.STANDARD)
        self.assertEqual(value({"$toString": "$v"}, {"v": wanted}, set()), cases.STANDARD)

    def test_input_and_output_formats_have_independent_examples(self):
        for form, text, data in (("base64", "AAE=", b"\0\1"), ("base64", "+//v", b"\xfb\xff\xef"),
                                 ("base64url", "-__v", b"\xfb\xff\xef"), ("hex", "009977", b"\0\x99\x77"),
                                 ("utf8", "a\0é", b"a\0\xc3\xa9")):
            b = Binary(data)
            self.assertEqual(convert(text, "binData", form), b)
            self.assertEqual(convert(text, {"type": 5}, form), b)
            self.assertEqual(convert(b, 2, form), text)
        self.assertEqual(convert("AAff", "binData", "hex"), Binary(b"\xaa\xff"))
        self.assertEqual(value({"$toString": "$v"}, {"v": Binary(b"\xff")}, set()), "/w==")

    def test_invalid_input_uses_fallback_but_unknown_format_stays_outside(self):
        for data, kind, form in ((cases.STANDARD, "binData", "uuid"), (cases.STANDARD, 5, "base64"),
                                 ("bad", cases.UUID, "uuid"), ("hn3uUsMxSE6S0cVkebjmfg==", cases.UUID, "base64")):
            with self.assertRaisesRegex(ExpressionFailure, "convert.error"):
                convert(data, kind, form)
            self.assertEqual(convert(data, kind, form, onError="bad"), "bad")
        for fmt in ("other", "base64url", "hex"):
            with self.assertRaises(Unsupported):
                convert("A=", "binData", fmt, onError="hidden")

    def test_binary_targets_keep_all_bytes_and_use_the_requested_subtype(self):
        original = Binary(bytes(range(16)))
        uuid = Binary(original.data, 4)
        self.assertEqual(convert(original, cases.UUID, "uuid"), uuid)
        self.assertEqual(convert(uuid, 5, "base64", onError=None), original)
        with self.assertRaises(Violation):
            check(convert(original, cases.UUID, "uuid"), original, {})
        with self.assertRaises(Violation):
            check(convert(uuid, 5, "base64"), uuid, {})
        with self.assertRaises(Violation):
            check(convert(original, cases.UUID, "uuid"), Binary(bytes(16), 4), {})
        with self.assertRaises(Unsupported):
            convert(Binary(b"short"), cases.UUID, "uuid", onError=None)

    def test_uuid_null_probe_is_not_a_wildcard(self):
        step = cases.null_probe().steps[1]
        response = {"ok": 1, "cursor": {"id": Long(0), "ns": "contract.agg_uuid_null",
                                         "firstBatch": [{"_id": 1, "value": None}]}}
        check(step.expect, response, {})
        check(step.review.expect, {"ok": 0}, {})
        with self.assertRaises(Violation):
            check(step.review.expect, response, {})
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 0}, {})
        response["cursor"]["firstBatch"][0]["value"] = Binary(bytes(16), 4)
        with self.assertRaises(Violation):
            check(step.expect, response, {})
        with self.assertRaises(ExpressionFailure):
            value({"$toUUID": 3}, {}, set())
        with self.assertRaises(Unsupported):
            value({"$toUUID": "$missing"}, {}, set())
