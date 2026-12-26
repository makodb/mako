"""Test projection and execution work under both compound key orders."""

import unittest

import contract
from mongo80 import covered_paths as cp
from mongo80.terms import Unsupported, Violation, check


class CoveredProjection(unittest.TestCase):
    def test_missing_and_explicit_null(self):
        for fields, result in (({}, {}), ({"a": None}, {}), ({"a": {}}, {"a": {}}),
                               ({"a": {"b": None}}, {"a": {"b": None}})):
            row = {"_id": 1, **fields}
            spec = {"a.b": 1}
            self.assertEqual(cp.projected(row, spec), {"_id": 1, **result})
            self.assertEqual(cp.from_key(row, spec, "a.b"), {"_id": 1, "a": {"b": None}})
            self.assertEqual(cp.from_key(row, {**spec, "_id": 0}, "a.b"), {"a": {"b": None}})

    def test_multikey_requires_document(self):
        for field in ([], [{"b": 3}], {"b": []}, {"b": [1, 2]}):
            with self.assertRaises(Unsupported):
                cp.from_key({"_id": 1, "a": field}, {"a.b": 1}, "a.b")
        row = {"a": [{"b": 1, "c": 7}, {"d": 2}]}
        self.assertEqual(cp.projected(row, {"a.b": 1}), {"a": [{"b": 1}, {}]})

    def test_order_and_work_are_distinct(self):
        front, back = [cp.trial("a", rev, False).steps for rev in (False, True)]
        self.assertEqual(list(front[5].request["hint"]), ["_id", "a"])
        self.assertEqual(list(back[5].request["hint"]), ["a", "_id"])
        for probe, count in ((front[4], 0), (back[4], 3)):
            stats = {"totalDocsExamined": count, "totalKeysExamined": 1, "nReturned": 1}
            reply = {"ok": 1, "executionStats": stats}
            check(probe.expect, reply, {})
            for bad in ({"nReturned": 2}, {"totalDocsExamined": 1}, {"totalKeysExamined": 0}):
                with self.assertRaises(Violation):
                    check(probe.expect, {**reply, "executionStats": {**stats, **bad}}, {})

    def test_competing_readings_validate_on_both_transports(self):
        registry = contract.rulebook()
        for driver in (False, True):
            plans = list(cp.histories(driver=driver))
            self.assertEqual(sum(len(p.steps) for p in plans), 332)
            used = {k for p in plans for s in p.steps for k in s.rules}
            reviews = [s.review.rule for p in plans for s in p.steps if getattr(s, "review", None)]
            self.assertEqual(len(reviews), 84)
            used.update(reviews)
            contract.validate(plans, {k: registry[k] for k in used}, "client" if driver else "wire")
