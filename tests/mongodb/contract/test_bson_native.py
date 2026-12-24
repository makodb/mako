import unittest

import contract
import bsoncodec
import sources
from mongo80 import bson_cases as sample, bson_types, expressions, predicate, query, reductions, schema, writes
from mongo80 import joins
from mongo80.terms import BsonLimit, DBPointer, Long, ObjectId, Symbol, Undefined, Unsupported, Violation, check


class NativeBson(unittest.TestCase):
    def test_type_codes_from_manual_and_libbson(self):
        table = list(sources.rows("bson_tags"))
        self.assertEqual(len(table), 21)
        self.assertTrue(all(r["witness"] == "bson_native" for r in table))
        self.assertEqual({r["alias"] for r in table if r["deprecated"]},
                         {"undefined", "symbol", "dbPointer", "javascriptWithScope"})
        by_name = {r["alias"]: r for r in table if r["witness"]}
        self.assertEqual(len(by_name), len(bson_types.CODES))
        for doc in sample.typed():
            wire = bsoncodec.encode(doc)
            check(doc, bsoncodec.decode(wire), {})
            if "v" not in doc:
                continue
            v = doc["v"]
            record = by_name[bson_types.name(v)]
            tag, _ = bsoncodec.element(v)
            self.assertEqual((tag, tag), (record["byte"], record["selector"] % 256))
            self.assertEqual(record["alias"], bson_types.selector(record["selector"]))

    def test_native_keys_have_no_payload_and_do_not_match_an_integer(self):
        for key, tag, number in ((sample.LOW, 255, -1), (sample.HIGH, 127, 127)):
            self.assertIsInstance(key, BsonLimit)
            self.assertEqual(bsoncodec.element(key), (tag, b""))
            self.assertEqual(bsoncodec.encode({"v": key}), bytes([8, 0, 0, 0, tag, 118, 0, 0]))
            self.assertFalse(predicate.equals(key, number))
            with self.assertRaises(Violation):
                check({"v": key}, {"v": number}, {})
        for value in (True, 1.0, "unknown", 255, 0):
            with self.assertRaises(Unsupported):
                bson_types.selector(value)

    def test_legacy_tag_layout_and_rejection(self):
        oid = ObjectId(bytes(range(12)))
        self.assertEqual(bsoncodec.element(Undefined()), (6, b""))
        self.assertEqual(bsoncodec.element(DBPointer("a.b", oid)), (12, b"\x04\0\0\0a.b\0" + oid.data))
        self.assertEqual(bsoncodec.element(Symbol("α")), (14, b"\x03\0\0\0\xce\xb1\0"))
        for tag, malformed in ((12, b"\x04\0\0\0a.b\0" + oid.data[:-1]),
                               (12, b"\x04\0\0\0a\0b\0" + oid.data),
                               (14, b"\x02\0\0\0xy"), (14, b"\xff\xff\xff\xff")):
            raw = bsoncodec.i32(8 + len(malformed)) + bytes([tag]) + b"v\0" + malformed + b"\0"
            with self.assertRaises(Violation):
                bsoncodec.decode(raw)
        for expected, actual in ((Undefined(), None), (Symbol("x"), "x"), (DBPointer("a.b", oid), oid)):
            with self.assertRaises(Violation):
                check(expected, actual, {})

    def test_null_does_not_match_undefined_in_8_0(self):
        filters = sample.null_filters()
        for selector, required in zip(filters, [[1, 4, 5, 6]] * 3 + [[2, 3, 6]] * 2 + [[1, 5, 6]], strict=True):
            matches = predicate.predicate(selector, set())
            self.assertEqual([r["_id"] for r in sample.legacy() if matches(r)], required)
        local, foreign = sample.join_data()
        for row in local:
            spec = sample.join_cases.equality("stock")
            self.assertEqual([r["_id"] for r in joins.match(row, foreign, spec, set())], [10, 12])

    def test_array_member_and_array_value_have_distinct_types(self):
        def found(selector):
            match = predicate.predicate({"v": {"$type": selector}}, set())
            return [r["_id"] for r in sample.typed() if match(r)]

        self.assertEqual(found([-1, 127]), [1, 5, 18])
        self.assertEqual(found("number"), [2, 5, 14, 16, 17])
        self.assertEqual(found([13, 15]), [12, 13])
        self.assertEqual(found("array"), [5])
        for value in (sample.LOW, sample.HIGH):
            self.assertTrue(schema.fits(value, ["minKey", "maxKey"]))
            self.assertFalse(schema.fits([value], ["minKey", "maxKey"]))
            self.assertEqual(expressions.value({"$type": "$v"}, {"v": [value]}, set()), "array")
        self.assertTrue(expressions.value({"$isNumber": "$v"}, {"v": sample.parse("0.5")}, set()))
        self.assertFalse(expressions.value({"$isNumber": "$v"}, {"v": True}, set()))

    def test_direction_ties_and_subtypes(self):
        rows = sample.scalars()
        ordered = query.order(rows, {"v": 1, "_id": 1}, set())
        self.assertEqual([r["_id"] for r in ordered],
                         [6, 21, 8, 22, 14, 7, 3, 11, 16, 9, 17, 2, 19, 18, 15, 10, 4, 13, 5, 20, 12, 1])
        reversed_rows = query.order(rows, {"v": -1, "_id": -1}, set())
        self.assertEqual(ordered, list(reversed(reversed_rows)))
        for tie in (({}, {"v": None}), ({"v": Long(1)}, {"v": 1})):
            with self.assertRaisesRegex(Unsupported, "ambiguous"):
                query.order(tie, {"v": 1}, set(), allow_unique=True)
        rows = [{"v": [2], "_id": 1}, {"v": 1, "_id": 2}]
        self.assertEqual(query.order(rows, {"v": 1, "_id": 1}, set()), rows[::-1])
        with self.assertRaisesRegex(Unsupported, "ambiguous"):
            query.order([{"v": [1]}, {"v": 1}], {"v": 1}, set(), allow_unique=True)

    def test_query_brackets_and_expression_order(self):
        selected = predicate.predicate({"v": {"$gt": 0}}, set())
        self.assertFalse(selected({"v": sample.HIGH}))
        self.assertFalse(selected({"v": True}))
        self.assertEqual(expressions.compare("$cmp", sample.HIGH, 0), 1)
        self.assertEqual(expressions.compare("$cmp", sample.LOW, None), -1)
        values = [r["v"] for r in sample.scalars() if "v" in r]
        self.assertIs(reductions.reduce_values("$max", values), sample.HIGH)
        self.assertIs(reductions.reduce_values("$min", values), sample.LOW)

    def test_update_extrema_set_absent_values_and_skip_ties(self):
        state = {1: {"_id": 1}}
        changes = []
        for change in sample.changes():
            query_body = {"update": "c", "updates": [{"q": {}, "u": change}]}
            changes.append(writes.update(state, query_body, set()).fields["nModified"].value)
        self.assertEqual(changes, [1, 0, 0, 1])
        self.assertEqual(state[1], {"_id": 1, "low": 1, "high": 0})
        restart = sample.type_cases(True)
        self.assertTrue(restart.steps[1].reopen_before)
        contract.recovery_boundary(restart, 1)
