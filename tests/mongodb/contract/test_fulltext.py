import unittest

import contract
from mongo80 import fulltext, fulltext_cases as cases
from mongo80.terms import Scores, Violation, check


class FullTextTests(unittest.TestCase):
    def test_query_disjunction_in_match_requires_indexes_even_with_text(self):
        index = cases.prepare("alternates").state.catalog.indexes
        for key, expected in ((3, [1, 2, 3, 13]), (14, [1, 2, 3, 13, 14])):
            selector = {"$or": [cases.search("tea"), {"_id": key}]}
            answer = fulltext.select(cases.data(), index, selector, {"_id": 1}, None, set())
            self.assertEqual([r["_id"] for r in answer], expected)
            result = fulltext.pipeline(cases.data(), index, [{"$match": selector}], set())
            check(result, list(reversed(answer)), {})
            with self.assertRaises(Violation):
                check(result, answer + [answer[0]], {})
        with self.assertRaisesRegex(fulltext.ExpressionFailure, "fulltext.match_or"):
            fulltext.pipeline(cases.data(), index, [{"$match": {"$or": [cases.search("tea"), {"flag": 1}]}}], set())
        overlap, disjoint, errors = cases.aggregation_or()
        for h in (overlap, disjoint):
            self.assertEqual(h.steps[2].review.rule, "fulltext.aggregation_or")
            check(h.steps[2].review.expect, {"ok": 0}, {})
            with self.assertRaises(Violation):
                check(h.steps[2].expect, {"ok": 0}, {})
        for s in errors.steps[2:4]:
            check(s.expect, {"ok": 0}, {})
            with self.assertRaises(Violation):
                check(s.expect, {"ok": 1}, {})

    def test_complete_terms_phrases_and_negation(self):
        m = cases.prepare("offline")
        for raw, matches in (("tea mint", [1, 2, 3, 10, 13]), ('"green tea" cake', [1]),
                             ("tea -mint -cake", [1, 13]), ("-mint", []), ("blue", []),
                             ("blueberry", [4, 5]), ("cafe", [6, 7]), ("the and", [])):
            selected = fulltext.search(cases.data(), m.state.catalog.indexes, cases.search(raw), set())
            self.assertEqual([d["_id"] for d in selected], matches)

    def test_score_order_allows_ties_and_rejects_extra_missing_and_corrupt_members(self):
        m = cases.prepare("offline")
        spec = {"find": "items", "filter": cases.search("tea"), **cases.scores()}
        pattern = fulltext.find(cases.data(), m.state.catalog.indexes, spec, set())
        self.assertIs(type(pattern), Scores)
        items = [{**row, "score": float(7 - i)} for i, row in enumerate(pattern.members)]
        check(pattern, items, {})
        check(pattern, [{**row, "score": 2.5} for row in reversed(items)], {})
        for wrong in (items[::-1], items[1:], items + items[:1], items[:2] * 2):
            with self.assertRaises(Violation):
                check(pattern, wrong, {})
        for wrong in (True, "abc", float("inf"), float("nan")):
            with self.assertRaises(Violation):
                check(pattern, [{**items[0], "score": wrong}, *items[1:]], {})

    def test_one_index_and_reopen(self):
        m = cases.prepare("offline")
        m.issue({"createIndexes": m.collection, "indexes": [{"key": {"v": "text"}, "name": "other"}]})
        check(m.steps[-1].expect, {"ok": 0}, {})
        self.assertEqual(set(m.state.catalog.indexes), {"_id_", "words"})
        self.assertIn(cases.lifecycle(True), contract.compile_plans("storage"))
        self.assertIn(cases.lifecycle(True), contract.compile_plans("text-search"))
