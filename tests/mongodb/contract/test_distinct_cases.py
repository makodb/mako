"""Published distinct inputs, logical projections and index exceptions."""

import ast
import unittest

import contract
import distinct_fixtures
import sources
from mongo80 import decimal128, distinct_cases as dc
from mongo80.terms import Long, Undefined, Unsupported, Violation, check, same_pattern


class DistinctCases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("distinct_cases")

    def test_literal_only(self):
        def literal(text):
            return distinct_fixtures.literal(ast.parse(text, mode="eval").body)
        self.assertEqual(literal('[{a: NumberInt(2)}, undefined, null, NumberDecimal(1)]'),
                         [{"a": {"$numberInt": "2"}}, {"$undefined": True}, None, {"$numberDecimal": "1"}])
        for text in ("f()", "NumberInt(1+2)", "NumberDecimal(n)", "undefined.value", "{a: 1, a: 2}",
                     "{[key]: 1}", "NumberInt(True)", "Something", "[x for x in []]"):
            with self.assertRaises(ValueError):
                literal(text)

    def test_inventory_matches_both_sets_of_requests(self):
        self.assertEqual([row["case"] for row in self.rows], list(range(1, 24)))
        self.assertEqual({row["case"]: row["issue"] for row in self.rows if row["issue"]}, {
            2: "SERVER-14832", 3: "SERVER-31343", 4: "SERVER-14832",
            8: "SERVER-83620", 13: "SERVER-83620", 18: "SERVER-14832"})
        for row in self.rows:
            raw, driver = (dc.trial(row, d, False) for d in (False, True))
            before, after = raw.steps[1], raw.steps[-1]
            self.assertEqual(before.request, after.request)
            self.assertEqual(raw.steps[-2].request, {**after.request, "hint": {"$natural": 1}})
            self.assertEqual(bool(after.review), row["issue"] is not None)
            self.assertTrue(same_pattern(before.expect, after.review.expect if after.review else after.expect))
            self.assertTrue(same_pattern(after.expect, driver.steps[-1].expect.fields["reply"]))
            if after.review:
                alternate = driver.steps[-1].review.expect
                self.assertEqual(alternate.fields["events"], driver.steps[-1].expect.fields["events"])
                self.assertTrue(same_pattern(alternate.fields["reply"], before.expect))
                self.assertFalse(same_pattern(after.expect, before.expect))
            view = dc.trial(row, False, True)
            self.assertTrue(same_pattern(view.steps[-1].expect, before.expect))
        with self.assertRaises(Unsupported):
            dc.example({**self.rows[0], "result": [None]})
        with self.assertRaises(Unsupported):
            dc.example({**self.rows[1], "resultWithIndex": []})

    def test_values_are_whole_and_grouped_by_bson_comparison(self):
        docs = [{"a": [1, Long(1), 1.0, decimal128.parse("1"), True, None, Undefined(), {}, [2], []]},
                {"a": [{"b": 2, "c": 3}, {"c": 3, "b": 2}]}, {}, {"a": []}]
        values = dc.required(dc.logical(docs, "a", {}))
        expected = [True, None, Undefined(), {}, [2], [], {"c": 3, "b": 2}, {"b": 2, "c": 3}]
        for n in (1, Long(1), 1.0, decimal128.parse("1")):
            check(values, [*expected, n], {})
        for wrong in (expected, [*expected, 1, 1.0], [*expected, False], [*expected[:-1], expected[-2], 1]):
            with self.assertRaises(Violation):
                check(values, wrong, {})

    def test_sparse_filter_and_hint_failure_recovery(self):
        cases = dc.hints(False).steps
        self.assertEqual([s.request.get("hint") for s in cases[-5:-3]], [{"x": 1}, "x_1"])
        for step in cases[-5:-3]:
            check(step.expect, {"ok": 1, "values": []}, {})
        for step in cases[-3:-1]:
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": 2, "errmsg": "unrelated"}, {})
        check(cases[-1].expect, {"ok": 1, "values": [1]}, {})

    def test_omitted_query_after_each_rejection(self):
        steps = dc.syntax(False).steps
        contract.ledger.options([dc.syntax(False)])
        self.assertEqual([s.invalid_type for s in steps[1:6:2]], ["key", "query", None])
        self.assertEqual(steps[5].request["key"], "a\0b")
        for step, code in zip(steps[1:6:2], (14, 14, 31032), strict=True):
            check(step.expect, {"ok": 0, "code": code, "errmsg": "invalid"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": code + 1, "errmsg": "invalid"}, {})
        for step in steps[2:7:2]:
            self.assertNotIn("query", step.request)
            check(step.expect, {"ok": 1, "values": [2, 1, 3, None]}, {})
        self.assertEqual(steps[-1].request["query"], {})

    def test_both_complete_schedules_validate_before_dispatch(self):
        registry = contract.rulebook()
        for driver in (False, True):
            plans = list(dc.histories(self.rows, driver=driver))
            self.assertEqual(len(plans), 49)
            used = {k for p in plans for s in p.steps for k in s.rules}
            used.update(s.review.rule for p in plans for s in p.steps if getattr(s, "review", None))
            contract.validate(plans, {k: registry[k] for k in used}, "client" if driver else "wire")
