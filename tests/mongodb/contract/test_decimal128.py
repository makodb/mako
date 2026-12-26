import unittest

import contract
import bsoncodec
import decimal_corpus
import sources
from mongo80 import decimal_cases, decimal_inputs
from mongo80.decimal128 import SIGN, NAN, InvalidDecimal, finite, parse, render
from mongo80.predicate import predicate
from mongo80.terms import Decimal128, Unsupported, Violation, check


class DecimalTests(unittest.TestCase):
    def test_retained_corpus_counts(self):
        rows = sources.rows("decimal")
        self.assertEqual(len(rows), 8)
        self.assertEqual({key: sum(r[key] for r in rows)
                          for key in ("valid", "alternateText", "parseErrors", "lossyText", "alternateBson")},
                         {"valid": 606, "alternateText": 319, "parseErrors": 131, "lossyText": 8,
                          "alternateBson": 1})

    def test_corpus_checker_rejects_bad_decimal_examples(self):
        doc = {"bson_type": "0x13", "test_key": "d"}
        case = {"description": "zero", "canonical_bson": "180000001364000000000000000000000000000000403000",
                "canonical_extjson": '{"d":{"$numberDecimal":"0"}}'}
        decimal_corpus.verify({**doc, "valid": [case]}, "control")
        for key in ("canonical_extjson", "degenerate_extjson"):
            with self.assertRaises(ValueError):
                decimal_corpus.verify({**doc, "valid": [{**case, key: '{"d":{"$numberDecimal":"1"}}'}]}, "bad")
        with self.assertRaises(ValueError):
            decimal_corpus.verify({**doc, "parseErrors": [{"description": "valid zero", "string": "0"}]}, "bad")

    def test_zero_sign_scale_and_special_encodings(self):
        for text in ("0", "-0", "0.0000", "2.50", "-2.5", "1E-6176", "1.0E+3", "1E-7",
                     "0.000001", "1234567890123456789012345678901234", "Infinity", "-Infinity", "NaN"):
            with self.subTest(text=text):
                self.assertEqual(render(parse(text)), text)
        for bits in (NAN | SIGN | 1, 0, 2**128 - 1):
            data = {"d": Decimal128(bits)}
            self.assertEqual(bsoncodec.decode(bsoncodec.encode(data)), data)
        for a, b in (("0", "-0"), ("2.5", "2.50"), ("0.00", "0")):
            with self.assertRaises(Violation):
                check(parse(a), parse(b), {})
        with self.assertRaises(Violation):
            check(parse("NaN"), Decimal128(NAN | 1), {})

    def test_clamping_and_exact_or_error(self):
        self.assertEqual(finite(parse("1E+6144")), (False, 10**33, 6111))
        self.assertEqual(finite(parse("-10e-6177")), (True, 1, -6176))
        self.assertEqual(finite(parse("0E+9999999999")), (False, 0, 6111))
        self.assertEqual(finite(parse("0E-9999999999")), (False, 0, -6176))
        self.assertEqual(finite(parse("1" + "0" * 34)), (False, 10**33, 1))
        for text in ("", " 5", "٥", "0x01", "1.2.3", "1.0a", "3e--1", "e", "1E-6177", "1E6145",
                     "1" * 35, "sNaN", "NaN!", "1e-999999999999999"):
            with self.subTest(text=text), self.assertRaises(InvalidDecimal):
                parse(text)
        with self.assertRaises(Unsupported):
            parse("0" * 32769)

    def test_aliases_and_numeric_equality_serve_different_purposes(self):
        for alias, length in (("decimal", 12), ("number", 15), ("double", 1)):
            match = predicate({"v": {"$type": alias}}, set())
            self.assertEqual(sum(match(d) for d in decimal_cases.samples()), length)
        self.assertTrue(predicate({"v": 42}, set())({"v": parse("42")}))
        self.assertTrue(predicate({"v": parse("2.5")}, set())({"v": 2.5}))
        self.assertFalse(predicate({"v": parse("0.1")}, set())({"v": 0.1}))
        self.assertFalse(predicate({"v": {"$type": "decimal"}}, set())({"v": 2.5}))

    def test_little_endian_layout_and_recovery(self):
        value = parse("-1.00")
        expected = (SIGN | (6174 << 113) | 100).to_bytes(16, "little")
        self.assertEqual(bsoncodec.element(value), (19, expected))
        for cut in range(16):
            with self.assertRaises(Violation):
                bsoncodec.Reader(expected[:cut]).value(19, 0)
        raw, clients = decimal_inputs.histories(sources.rows("bson_corpus"))
        self.assertCountEqual([p.name for p in contract.compile_plans("bson-decimal")],
                              ["decimal_wire", "driver-decimal128", "decimal_restart",
                               *(p.name for p in raw + clients)])
        restart = decimal_cases.roundtrip(reopen=True)
        self.assertIn("storage.journal", restart.steps[0].rules)
        self.assertIn("storage.recover", restart.steps[1].rules)
        self.assertTrue(restart.steps[1].reopen_before)
