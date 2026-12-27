"""Empty string, nullable operands and order of validation."""

from dataclasses import replace
import unittest

import run
from mongo80 import aggregation, stable_client, text_cases, text_transform_cases
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Long, Undefined, Violation, check


def evaluate(name, args, **row):
    return value({"$" + name: args}, row, set())


class TextEdges(unittest.TestCase):
    def test_endpoint_comparisons_keep_the_same_rows_and_ground_readback(self):
        wire = {p.name.removeprefix("aggregate-"): p for p in text_cases.histories()}
        driver = {p.name.removeprefix("driver-"): p for p in stable_client.ordinary(text_cases.clients())}
        for name, field, closed, positions in (
                ("indexOfCP_end", "atEnd", [0, 3, 2, 3, 3], [0, -1, -1, -1, -1]),
                ("indexOfCP_equal", "equal", [-1, 1, 1, 1, 1], [-1] * 5),
                ("indexOfCP_zero", "zero", [0] * 5, [0, -1, -1, -1, -1])):
            raw, call = wire[name].steps[1], driver[name].steps[1]
            self.assertEqual(raw.review.rule, "text.search_positions")
            self.assertEqual(call.review.rule, "client.search_positions")
            for operation, counterpart, expected in ((raw, call, closed), (raw.review, call.review, positions)):
                rows = operation.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(rows, counterpart.expect.fields["rows"])
                self.assertEqual([row[field] for row in rows], expected)
                if field == "atEnd":
                    self.assertEqual([row["beyond"] for row in rows], [-1] * 5)
            self.assertTrue(run.independent_tail(wire[name], 2))
            self.assertFalse(run.independent_tail(wire[name], 1))
            changed = replace(raw, review=replace(raw.review, expect=raw.expect))
            self.assertFalse(run.independent_tail(replace(wire[name], steps=(
                wire[name].steps[0], changed, wire[name].steps[2])), 2))

    def test_slice_equivalence_has_its_own_offsets_and_zero_length_controls(self):
        plan = next(p for p in text_cases.histories() if p.name == "aggregate-cp_slice_equivalence")
        step = plan.steps[1]
        self.assertIsNone(step.review)
        rows = step.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([r["slice"] for r in rows], ["", "", "", "", "\0", "\u0301", ""])
        self.assertEqual([r["relative"] for r in rows], [0] * 7)
        self.assertEqual([r["absolute"] for r in rows], [0, 0, 1, 3, 1, 1, 1])
        client = next(p for p in stable_client.ordinary(text_cases.clients())
                      if p.name == "driver-cp_slice_equivalence")
        self.assertEqual(client.steps[1].expect.fields["rows"], rows)
        self.assertTrue(run.independent_tail(client, 2))

    def test_independent_readback_requires_the_exact_driver_search_schedule(self):
        plans = [p for p in stable_client.ordinary(text_cases.clients()) if p.name.startswith("driver-indexOf")]
        self.assertEqual(len(plans), 12)
        for p in plans:
            self.assertEqual([i for i in range(1, 4) if run.independent_tail(p, i)], [2])
            tail = replace(p.steps[-1], request={**p.steps[-1].request, "collection": "outside"})
            self.assertFalse(run.independent_tail(replace(p, steps=(*p.steps[:2], tail)), 2))

    def test_every_combination_of_missing_null_undefined_and_present_fields(self):
        _, rows, pipeline = next(text_transform_cases.replacement_cases())
        result = aggregation.pipeline(rows, pipeline, set())
        self.assertEqual(len(result), 4**3)
        self.assertEqual(result[0], {"_id": 1, "first": "axb", "every": "axx"})
        for i, row in enumerate(result[1:], 2):
            self.assertEqual(row, {"_id": i, "first": None, "every": None})

    def test_replace_never_rescans_and_empty_needles_include_edges(self):
        for value, token, sub, first, every in (
                ("", "", "s", "s", "s"), ("..", "", "xy", "xy..", "xy.xy.xy"),
                ("ab", "", "", "ab", "ab"), ("aa", "", "a", "aaa", "aaaaa"),
                ("ababa", "aba", "c", "cba", "cba"), ("..", ".", "..", "...", "...."),
                ("a\0b", "", "é", "éa\0b", "éaé\0ébé")):
            args = {"input": value, "find": token, "replacement": sub}
            self.assertEqual(evaluate("replaceOne", args), first)
            self.assertEqual(evaluate("replaceAll", args), every)
        self.assertEqual(evaluate("replaceAll", {"input": "🚀", "find": "", "replacement": "+"}), "+🚀+")

    def test_empty_multibyte_search_lengths_and_marker_are_separable(self):
        rows, pipeline, by_byte = text_transform_cases.boundaries()
        rules = set()
        by_point = aggregation.pipeline(rows, pipeline, rules)
        self.assertIn("text.replace_unicode", rules)
        # ASCII and empty replacement are controls. Both lengths count bytes.
        self.assertEqual([(row["length"], row["marker"]) for row in by_point],
                         [(7, 5), (6, 4), (8, 6), (10, 7), (11, 8), (17, 15), (3, 2), (6, 4)])
        self.assertEqual([(row["length"], row["marker"]) for row in by_byte],
                         [(7, 5), (7, 5), (9, 7), (14, 11), (17, 14), (23, 21), (3, 2), (7, 5)])
        for group in (by_point, by_byte):
            for expected in group:
                self.assertEqual(expected["length"], expected["size"])
                self.assertTrue(all(type(v) is int for v in expected.values()))
        self.assertEqual(evaluate("replaceAll", {"input": "e\u0301", "find": "", "replacement": "-"}),
                         "-e-\u0301-")

    def test_both_readbacks_are_independent_only_for_the_frozen_sequence(self):
        raw = text_transform_cases.boundary_raw()
        client = next(stable_client.ordinary([text_transform_cases.boundary_client()]))
        for plan in (raw, client):
            self.assertEqual([i for i in range(1, 4) if run.independent_tail(plan, i)], [2])
            insert, step, final = plan.steps
            tail = replace(final, request={**final.request, "other": 1})
            self.assertFalse(run.independent_tail(replace(plan, steps=(insert, step, tail)), 2))
            other = replace(step, review=replace(step.review, expect=step.expect))
            self.assertFalse(run.independent_tail(replace(plan, steps=(insert, other, final)), 2))
        wire, call = raw.steps[1], client.steps[1]
        self.assertEqual(wire.review.rule, "text.replace_octets")
        self.assertEqual(call.review.rule, "client.replace_octets")
        cursor = wire.expect.fields["cursor"]
        primary = cursor.fields["firstBatch"]
        alternate = wire.review.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(call.expect.fields["rows"], primary)
        self.assertEqual(call.review.expect.fields["rows"], alternate)
        for rows, accept, reject in ((primary, wire.expect, wire.review.expect),
                                     (alternate, wire.review.expect, wire.expect)):
            reply = {"ok": 1, "cursor": {"id": Long(0), "ns": cursor.fields["ns"], "firstBatch": rows}}
            check(accept, reply, {})
            with self.assertRaises(Violation):
                check(reject, reply, {})
            bad = [{**rows[0], "marker": Long(rows[0]["marker"])}, *rows[1:]]
            with self.assertRaises(Violation):
                check(accept, {**reply, "cursor": {**reply["cursor"], "firstBatch": bad}}, {})

    def test_missing_key_is_different_from_a_supplied_missing_path(self):
        args = {"input": "a", "find": "a", "replacement": "r"}
        for key in args:
            for op in ("replaceOne", "replaceAll"):
                self.assertIsNone(evaluate(op, {**args, key: "$absent"}))
                for bad in ([1, 2, 3], {k: v for k, v in args.items() if k != key}, {**args, "extra": True}):
                    with self.assertRaisesRegex(ExpressionFailure, "text.replace_shape"):
                        evaluate(op, bad)

    def test_replacement_type_failure_precedes_null_propagation(self):
        for op in ("replaceOne", "replaceAll"):
            for invalid in (3, "$obj", [1], {"x": 2}, 2.5):
                for i, key in enumerate(("input", "find", "replacement")):
                    args = {"input": None, "find": "$absent", "replacement": None, key: invalid}
                    with self.assertRaisesRegex(ExpressionFailure, "text.replace_type") as bad:
                        evaluate(op, args, obj={})
                    self.assertEqual(bad.exception.code, 51746 - i if op == "replaceOne" else None)
        for first, code in (("abc", 51745), (1.5, 51746)):
            with self.assertRaises(ExpressionFailure) as bad:
                evaluate("replaceOne", {"input": first, "find": [], "replacement": 2})
            self.assertEqual(bad.exception.code, code)

    def test_empty_intervals_obey_explicit_offsets_in_each_unit(self):
        for op, length in (("indexOfBytes", 6), ("indexOfCP", 3)):
            for start, end, expected in ((0, 0, 0), (1, 1, 1), (length, length, length), (1, 0, -1),
                                         (length + 1, length + 2, -1), (0, 9, 0)):
                self.assertEqual(evaluate(op, ["a🚀b", "", Long(start), float(end)]), expected)
            self.assertEqual(evaluate(op, ["a🚀b", "b", 0, length]), length - 1)
            self.assertEqual(evaluate(op, ["", ""]), 0)
            self.assertEqual(evaluate(op, ["", "", 3]), -1)

    def test_nullish_search_precedence_and_published_error_codes(self):
        for op, number in (("indexOfBytes", 40091), ("indexOfCP", 40093)):
            for v in (None, "$missing", "$undefined"):
                for arg in (None, 4, "$absent", "string"):
                    self.assertIsNone(evaluate(op, [v, arg], undefined=Undefined()))
            for args, code in (([1, "a"], number), (["a", None], number + 1), (["a", "$missing"], number + 1),
                               (["a", "a", 1.5], 40096), (["a", "a", 0, "0"], 40096),
                               (["a", "a", -1], 40097), (["a", "", 1, -1], 40097)):
                with self.assertRaises(ExpressionFailure) as failure:
                    evaluate(op, args)
                self.assertEqual(failure.exception.code, code)
