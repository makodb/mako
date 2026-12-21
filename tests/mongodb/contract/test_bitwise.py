import unittest

import contract
from mongo80 import bitwise, bit_cases as cases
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
            for unsupported in (0, [], [0, 1024], 3.5, True, Binary(b"\xff", 2)):
                with self.assertRaises(Unsupported):
                    bitwise.test(name, unsupported, set())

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
