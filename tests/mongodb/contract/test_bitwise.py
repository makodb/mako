import unittest

import contract
from mongo80 import bitwise, bit_cases as cases
from mongo80.decimal128 import parse
from mongo80.expressions import ExpressionFailure, value
from mongo80.predicate import predicate
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def selected(op, mask, rows):
    match = predicate({"v": {op: mask}}, set())
    return [row["_id"] for row in rows if match(row)]


class BitwiseTests(unittest.TestCase):
    def test_equivalent_masks_and_distinct_quantifiers(self):
        rows = [{"_id": i, "v": i} for i in range(8)]
        groups = {"$bitsAllSet": [3, 7], "$bitsAllClear": [0, 4],
                  "$bitsAnySet": [1, 2, 3, 5, 6, 7], "$bitsAnyClear": [0, 1, 2, 4, 5, 6]}
        for name, expected in groups.items():
            for mask in (3, Long(3), Binary(b"\x03"), [0, 1]):
                self.assertEqual(selected(name, mask, rows), expected)

    def test_normalized_little_endian_and_extension(self):
        rows = cases.documents()
        high = Binary(bytes(25) + b"\x01")
        for mask in ([200], high):
            self.assertEqual(selected("$bitsAllSet", mask, rows), [6, 7, 9, 20])
        self.assertEqual(selected("$bitsAnySet", Binary(b"\x00\x01"), rows), [6, 7, 10, 18])
        self.assertEqual(selected("$bitsAllSet", [63, 200], rows), [6, 7, 9])
        self.assertIn(19, selected("$bitsAllClear", [8], rows))

    def test_numeric_eligibility_and_absence(self):
        for name in bitwise.TESTS:
            matches = selected(name, 35, cases.documents())
            self.assertEqual(5 in matches, 11 in matches)
            self.assertFalse(set(matches).intersection({12, 13, 14, 15, 16, 21}))
            for bad in (-1, [-1, 2]):
                self.assertTrue(bitwise.invalid({"v": {name: bad}}))
            for unsupported in ([0, Long(2**31)], 3.5, True, Binary(b"\xff", 4)):
                with self.assertRaises(Unsupported):
                    bitwise.test(name, unsupported, set())

    def test_empty_masks_quantify_only_over_eligible_inputs(self):
        docs = cases.indexed([None, True, 0, 2.5, [], [1.5], [1.5, 0], Binary(b""), Binary(b"\0", 1),
                              parse("NaN"), parse("1"), -1, float("nan"), float("inf"), [[0]]])
        for op in bitwise.TESTS:
            expected = [3, 7, 8, 9, 11, 12] if op.startswith("$bitsAll") else []
            for mask in (0, Long(0), [], 0.0, -0.0, parse("-0"), Binary(b""), Binary(bytes(256))):
                self.assertEqual(selected(op, mask, docs), expected)

    def test_one_predicate_never_combines_bits_from_different_members(self):
        docs = cases.indexed([[1, 2], [3], [], [3, 0], [None, 1], [1, 1], [[3]]])
        self.assertEqual(selected("$bitsAllSet", 3, docs), [2, 4])
        both = {"$bitsAllSet": 1, "$bitsAllClear": 2}
        for selector, expected in ((both, [1, 4, 5, 6]), ({"$elemMatch": both}, [1, 5, 6])):
            match = predicate({"v": selector}, set())
            self.assertEqual([d["_id"] for d in docs if match(d)], expected)

    def test_decimal_eligibility_is_exact_even_above_binary64_precision(self):
        values = ["1.0", "9007199254740993", "9223372036854775807", "-9223372036854775808",
                  "9223372036854775808", "-9223372036854775809", "0.99999999999999999999",
                  "1E-6176", "NaN", "Infinity", "-Infinity", "-0"]
        docs = cases.indexed([parse(n) for n in values])
        self.assertEqual(selected("$bitsAllSet", parse("1.00"), docs), [1, 2, 3])
        self.assertEqual(selected("$bitsAllClear", [parse("0")], docs), [4, 12])
        self.assertEqual(selected("$bitsAllSet", [63, 2**31 - 1], docs), [4])

    def test_mask_and_positions_agree_for_all_quantifiers_and_binary_tags(self):
        data = b"\x01" + bytes(14) + b"\x80"
        docs = cases.indexed([Binary(data, tag) for tag in range(5)] + [0, -1, 1, Binary(bytes(16)), Long(1)])
        for op in bitwise.TESTS:
            expected = selected(op, [Long(127), 0.0, 0, 127], docs)
            for tag in range(5):
                other = Binary(len(data).to_bytes(4, "little") + data)
                self.assertEqual(selected(op, Binary(data, tag), docs),
                                 selected(op, other, docs) if tag == 2 else expected)
        huge = Binary(bytes(1024) + b"\x02")
        docs = cases.indexed([huge, -1, 0, Long(1), Binary(b"\xff")])
        self.assertEqual(selected("$bitsAnySet", huge, docs), [1, 2])
        self.assertEqual(selected("$bitsAllSet", [8193], docs), [1, 2])
        self.assertEqual(selected("$bitsAllSet", [2**31 - 1], docs), [2])

    def test_legacy_length_contributes_to_both_field_and_operand(self):
        legacy = Binary(b"\x80", 2)
        docs = cases.indexed([legacy, 1, 128, Long(1 << 39), Long((1 << 39) | 1)])
        self.assertEqual(selected("$bitsAllSet", [0], docs), [1, 2, 5])
        self.assertEqual(selected("$bitsAllSet", [39], docs), [1, 4, 5])
        self.assertEqual(selected("$bitsAnySet", legacy, docs), [1, 2, 4, 5])
        self.assertEqual(selected("$bitsAllSet", legacy, docs), [1, 5])
        self.assertEqual(cases.decoded_ids(docs, {"v": {"$bitsAllSet": legacy}}), [{"_id": 1}, {"_id": 3}])
        for plans in (cases.edge_queries(), cases.edge_clients()):
            reviewed = [s for p in plans for s in p.steps if getattr(s, "review", None)]
            self.assertEqual(len(reviewed), 60)
            self.assertEqual(sum(s.expect != s.review.expect for s in reviewed), 40)
            for step in reviewed:
                if "events" in step.expect.fields:
                    self.assertEqual(step.expect.fields["events"], step.review.expect.fields["events"])

    def test_invalid_masks_and_positions_reject_independently_of_input(self):
        from mongo80 import query_constraints
        negative = 0
        for name, _, valid, bad, rule, _ in query_constraints.field_tests():
            if name in bitwise.TESTS:
                self.assertEqual(rule, "bits.reject")
                self.assertTrue(bitwise.invalid(bad))
                self.assertFalse(bitwise.invalid(valid))
                with self.assertRaises(Unsupported):
                    predicate(bad, set())
                negative += 1
        self.assertEqual(negative, 80)

    def test_expression_widths_null_and_identity(self):
        for name, identity in (("$bitAnd", -1), ("$bitXor", 0), ("$bitOr", 0)):
            check(value({name: []}, {}, set()), identity, {})
            self.assertIsNone(value({name: [None, 1]}, {}, set()))
            result = value({name: [Long(2), -1]}, {}, set())
            self.assertIs(type(result), Long)
            with self.assertRaises(Violation):
                check(result, int(result), {})
        self.assertEqual(value({"$bitNot": [-1]}, {}, set()), 0)
        check(value({"$bitNot": Long(-1)}, {}, set()), Long(0), {})
        check(value({"$bitAnd": [-5, Long(2**62)]}, {}, set()), Long(2**62), {})

    def test_type_errors_do_not_coerce_like_query_operands(self):
        for op in bitwise.OPERATIONS:
            for bad in ("5", 5.0, 1.5):
                with self.assertRaisesRegex(ExpressionFailure, "bits.type"):
                    value({op: [bad] if op == "$bitNot" else [bad, 1]}, {}, set())
        with self.assertRaises(Unsupported):
            value({"$bitNot": [1, 2]}, {}, set())

    def test_write_effects_and_driver_coverage(self):
        plans = contract.compile_plans("bitwise")
        self.assertCountEqual([h.name for h in plans], [h.name for h in [*cases.histories(), *cases.clients()]])
        plan = next(h for h in plans if h.name == "bits_write")
        self.assertEqual(plan.steps[1].expect.fields["nModified"].value, 4)
        self.assertEqual(plan.steps[3].expect.fields["value"]["_id"], 6)
        retained = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([d["_id"] for d in retained if d.get("first")], [6])
        self.assertTrue(all(i in {d["_id"] for d in retained} for i in (12, 13, 14, 15, 16, 21)))
        self.assertEqual(plans[-1].steps[1].request["api"], "mongoc_collection_aggregate")
        self.assertEqual(len(plans[-1].steps[1].expect.fields["events"]), 3)
