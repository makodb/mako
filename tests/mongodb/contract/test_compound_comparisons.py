"""Exact BSON comparison results, query candidate sets and legacy transport."""

import unittest

import bsoncodec
from mongo80 import comparison_cases as cases
from mongo80.expressions import MISSING, compare
from mongo80.predicate import predicate
from mongo80.terms import (Binary, DBPointer, Long, Regex, Symbol, Undefined, Unsupported,
                           Violation, check)


def ids(data, selector):
    match = predicate(selector, set())
    return [r["_id"] for r in data if match(r)]


class CompoundComparisons(unittest.TestCase):
    def test_published_inputs_have_independently_derived_answers(self):
        data = cases.arrays()
        self.assertEqual(ids(data, {"v": {"$gt": 2}}), [1, 2, 7, 8, 10, 11, 14, 18, 19, 22, 23])
        self.assertEqual(ids(data, {"v": {"$lt": 2}}), [0, 2, 12, 13, 14])
        self.assertEqual(ids(data, {"v": {"$lt": True}}), [5, 25])
        self.assertEqual(ids(data, {"v": {"$lt": []}}), [])
        self.assertEqual(ids(data, {"v": {"$lt": [3, 2]}}), [0, 2, 9, 10, 12, 14, 15, 17, 18, 19])
        self.assertEqual(ids(data, {"v": {"$gt": cases.LOW}}), [i for i in range(26) if i != 16])
        self.assertEqual(ids(data, {"v": {"$gte": cases.HIGH}}), [20, 21, 22, 23])

    def test_array_and_immediate_element_are_both_candidates(self):
        data = cases.rows([[[4]], [[5]], [[6]], [4], [5], [6], [[[4]]]])
        self.assertEqual(ids(data, {"v": {"$lt": [5]}}), [0, 3])
        self.assertEqual(ids(data, {"v": {"$gt": [5]}}), [0, 1, 2, 5, 6])
        both = {"$lt": [5], "$gt": [5]}
        self.assertEqual(ids(data, {"v": both}), [0])
        self.assertEqual(ids(data, {"v": {"$elemMatch": both}}), [])
        self.assertEqual(ids(data, {"v.0": {"$gt": [5]}}), [2, 6])
        self.assertEqual(ids(data, {"v": {"$all": [[5]]}}), [1, 4])
        self.assertEqual(ids(data, {"v": {"$all": [5, 5]}}), [4])

    def test_document_type_before_key_before_value(self):
        data = cases.rows([{"z": 0}, {"a": 1}, {"y": None}, {"a": 1, "b": 1}, {"b": 1, "a": 1},
                           {"a": 1.0}, {"a": True}, {}, [{"a": 1}]])
        self.assertEqual(ids(data, {"v": {"$lt": {"a": 1}}}), [2, 7])
        self.assertEqual(ids(data, {"v": {"$in": [{"a": 1}]}}), [1, 5, 8])
        self.assertEqual(ids(data, {"v": {"$gt": {"a": 1}}}), [0, 3, 4, 6])
        self.assertEqual(ids(data, {"v": {"$all": [{"a": 1, "b": 1}]}}), [3])

    def test_published_mixed_membership_counts_and_exact_complements(self):
        data = cases.mixed()
        results = [ids(data, query) for query in cases.mixed_in()]
        self.assertEqual([len(r) for r in results[:11]], [8, 7, 6, 5, 1, 0, 0, 1, 2, 1, 0])
        self.assertEqual(results[2], [3, 4, 5, 7, 8, 9])
        self.assertEqual(results[9], [12])
        for yes, no in zip(results[:11], results[11:], strict=True):
            self.assertEqual(sorted(yes + no), list(range(13)))

    def test_regex_matches_text_but_requires_identical_stored_regex(self):
        data = cases.pattern_values()
        self.assertEqual(ids(data, {"v": Regex("^ab")}), [0, 3, 5, 8, 10, 11])
        self.assertEqual(ids(data, {"v": Regex("^ab", "i")}), [0, 2, 3, 4, 6, 10, 11])
        self.assertEqual(ids(data, {"v": {"$all": [Regex("^ab"), 1]}}), [8])
        self.assertEqual(ids(data, {"v": "ab"}), [0, 3, 10, 11])
        for op in ("$in", "$nin", "$all"):
            with self.assertRaises(Unsupported):
                predicate({"v": {op: [1, {"$regex": "a"}]}}, set())

    def test_null_ranges_and_undefined_expression_rank(self):
        data = cases.rows([None, Undefined(), [None], [Undefined()], []]) + [{"_id": 5}]
        for op in cases.OPS:
            self.assertEqual(ids(data, {"v": {op: None}}), [0, 2, 5] if op in ("$gte", "$lte") else [])
        self.assertEqual(compare("$cmp", MISSING, Undefined()), 0)
        self.assertTrue(compare("$eq", MISSING, Undefined()))
        self.assertFalse(compare("$eq", MISSING, None))
        self.assertTrue(compare("$lt", MISSING, None))

    def test_expression_whole_order_and_relation_laws(self):
        data = cases.pairs()
        expected = [-1] * 31 + [1] * 31 + [0] * 5 + [0, 0, 0, 1, -1, -1, 1]
        for pair, sign in zip(data, expected, strict=True):
            a, b = (pair.get(k, MISSING) for k in ("a", "b"))
            self.assertEqual(compare("$cmp", a, b), sign)
            self.assertEqual(compare("$cmp", b, a), -sign)
            self.assertEqual([compare(op, a, b) for op in ("$eq", "$ne", *cases.OPS)],
                             [sign == 0, sign != 0, sign < 0, sign <= 0, sign > 0, sign >= 0])
        self.assertTrue(compare("$eq", [Symbol("a"), 1], ["a", Long(1)]))
        with self.assertRaises(Unsupported):
            compare("$cmp", DBPointer("n.a", cases.OID), DBPointer("n.b", cases.OID))

    def test_binary_layout_and_unsigned_order(self):
        for binary in (Binary(b""), Binary(b"ab", 1), Binary(b"", 2), Binary(b"ab", 2),
                       Binary(bytes(16), 3), Binary(bytes(16), 4)):
            doc = {"v": binary}
            self.assertEqual(bsoncodec.decode(bsoncodec.encode(doc)), doc)
        old = Binary(b"ab", 2)
        self.assertEqual(bsoncodec.element(old), (5, b"\6\0\0\0\2\2\0\0\0ab"))
        raw = bsoncodec.encode({"v": old})
        with self.assertRaisesRegex(Violation, "old binary length"):
            bsoncodec.decode(raw.replace(b"\2\2\0\0\0ab", b"\2\1\0\0\0ab"))
        self.assertTrue(compare("$gt", old, Binary(b"abcde")))
        self.assertTrue(compare("$gt", Binary(b"\xff"), Binary(b"\x7f")))
        self.assertTrue(compare("$lt", Binary(b"\xff"), Binary(b"\0", 1)))

    def test_reply_requires_order_membership_and_integer_operators(self):
        step = list(cases.histories())[-1].steps[1]
        batch = step.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual((batch[0]["cmp"], batch[0]["eq"]), (-1, False))
        for bad in (batch[:-1], [*reversed(batch)], [dict(batch[0], cmp=-1.0), *batch[1:]],
                    [dict(batch[0], eq=0), *batch[1:]]):
            with self.assertRaises(Violation):
                check(batch, bad, {})
