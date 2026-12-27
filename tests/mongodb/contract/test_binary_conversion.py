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
        rules = set()
        self.assertIsNone(value({"$toUUID": "$missing"}, {}, rules))
        self.assertIn("convert.uuid_missing", rules)
        self.assertNotIn("convert.uuid_null", rules)

    def test_hex_and_unpadded_url_lengths(self):
        for raw, url in [(b"", ""), (b"\xfb", "-w"), (b"\xfb\xff", "-_8"), (b"\xff" * 3, "____"),
                         (b"aaaa", "YWFhYQ"), (b"~\x8a>\xfd\xb6\xab", "foo-_bar")]:
            self.assertEqual(convert(Binary(raw), "string", "base64url"), url)
            self.assertEqual(convert(url, "binData", "base64url"), Binary(raw))
        self.assertEqual(convert(Binary(b"\x00\xfd\xa1"), "string", "hex"), "00FDA1")
        for malformed in ("BadLength", "Has+plus", "Has/Solidus"):
            with self.assertRaisesRegex(ExpressionFailure, "convert.error"):
                convert(malformed, "binData", "base64url")
            self.assertEqual(convert(malformed, "binData", "base64url", onError=False), False)
        for unsupported in ("YQ==", "Yf", "é"):
            with self.assertRaises(Unsupported):
                convert(unsupported, "binData", "base64url", onError=False)

    def test_bad_utf8_binary_falls_back_without_replacement(self):
        self.assertEqual(convert(Binary(b"\xe2\x82\xac"), "string", "utf8"), "€")
        for data in (b"\xe2\x82", b"\x80", b"\xc0\x80", b"\xed\xa0\x80"):
            with self.assertRaises(ExpressionFailure) as ctx:
                convert(Binary(data), "string", "utf8")
            self.assertEqual(ctx.exception.code, 241)
            self.assertEqual(convert(Binary(data), "string", "utf8", onError=42), 42)

    def test_target_subtypes_sizes_and_restrictions(self):
        for subtype in (3, 5):
            target = cases.target(subtype)
            check(Binary(bytes(16), subtype), convert("AAAAAAAAAAAAAAAAAAAAAA==", target, "base64"), {})
            for data in ("AAAAAA==", "abcdefgh", "AAAAAAAAAAAAAAAAAAAAAAA="):
                with self.assertRaisesRegex(ExpressionFailure, "convert.fixed_size") as ctx:
                    convert(data, target, "base64")
                self.assertEqual(ctx.exception.code, 13016802)
        for tag, code in [(2, 13016800), (6, 13016801), (7, 12910300), (-1, 4341107),
                          (900, 4341107), (1.5, 4341106), ("0", 4341108)]:
            with self.assertRaises(ExpressionFailure) as ctx:
                convert("abcdefgh", cases.target(tag), "base64")
            self.assertEqual(ctx.exception.code, code)
        for tag in (True, 8, 9, 7.0):
            with self.assertRaises(Unsupported):
                convert("abcdefgh", cases.target(tag), "base64")

    def test_release_and_manual_predictions_remain_separate(self):
        histories = {h.name: h.steps[1] for h in cases.histories()}
        for tag, out in [(0, "hn3uUsMxSE6S0cVkebjmfg=="), (4, "867dee52-c331-484e-92d1-c56479b8e67e")]:
            step = histories[f"aggregate-auto_{tag}"]
            reply = {"ok": 1, "cursor": {"id": Long(0), "ns": f"contract.agg_auto_{tag}",
                                         "firstBatch": [{"_id": 1, "out": out}]}}
            check(step.expect, reply, {})
            check(step.review.expect, {"ok": 0}, {})
            self.assertEqual(step.review.rule, "convert.listed_formats")
            with self.assertRaises(Violation):
                check(step.review.expect, reply, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0}, {})
        for src, dst in [(4, 255), (255, 0)]:
            step = histories[f"aggregate-user_{src}_{dst}"]
            self.assertEqual(step.review.rule, "convert.binary_identity")
            for tag, expected, other in [(src, step.review.expect, step.expect), (dst, step.expect, step.review.expect)]:
                result = Binary(bytes.fromhex("867dee52c331484e92d1c56479b8e67e"), tag)
                cursor = {"id": Long(0), "ns": f"contract.agg_user_{src}_{dst}", "firstBatch": [{"_id": 1, "out": result}]}
                check(expected, {"ok": 1, "cursor": cursor}, {})
                with self.assertRaises(Violation):
                    check(other, {"ok": 1, "cursor": cursor}, {})

    def test_literal_and_runtime_target_resolution(self):
        failures = {h.steps[2].subject.condition: h.steps[2] for h in cases.trials(driver=False)}
        self.assertEqual(len(failures), 19)
        for name in ("restricted_7", "field", "constant", "computed"):
            step = failures["binary_" + name]
            self.assertIn("convert.restricted", step.rules)
            self.assertEqual(step.expect.fields["code"], 12910300)
        self.assertEqual(failures["binary_format"].expect.fields["code"], 4341115)
        self.assertEqual(failures["binary_utf8"].expect.fields["code"], 241)
