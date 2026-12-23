from copy import deepcopy
from dataclasses import replace
import json
import unittest

import contract
import contract_export
import review_ledger
import sources


class ReviewTests(unittest.TestCase):
    def test_initial_questions_cannot_disappear(self):
        rules = contract.rulebook()
        data = json.loads((sources.SPEC / "reviews.json").read_text())
        summary = review_ledger.audit(rules, data)
        self.assertEqual(len(summary["remaining"]) + len(summary["decisions"]), 117)
        for key in ("mandatoryReview", "sourceReview", "decisions"):
            modified = deepcopy(data)
            if key == "decisions":
                modified[key].pop("api.required")
            else:
                modified[key].pop()
            with self.assertRaises(ValueError):
                review_ledger.audit(rules, modified)
        rules["api.required"]["publishedAgainst"] = "api.version"
        with self.assertRaisesRegex(ValueError, "unbound"):
            review_ledger.audit(rules)

    def test_supplemental_comparisons_cannot_replace_or_lose_decisions(self):
        rules = contract.rulebook()
        data = json.loads((sources.SPEC / "reviews.json").read_text())
        extra = data["supplemental"]
        self.assertEqual(review_ledger.audit(rules, data)["supplemental"], extra)
        extra["api.required"] = data["decisions"]["api.required"]
        with self.assertRaisesRegex(ValueError, "supplemental"):
            review_ledger.audit(rules, data)
        extra.pop("api.required")
        extra.pop("qe.delete_unsupported")
        with self.assertRaisesRegex(ValueError, "unbound"):
            review_ledger.audit(rules, data)

    def test_comparisons_need_their_paired_obligation(self):
        rules = contract.rulebook()
        plan = contract.compile_plans("stable")[0]
        step = next(s for s in plan.steps if s.review and s.review.rule == "api.required")
        self.assertEqual(contract_export.clause(rules["api.required"])["publishedAgainst"], "api.missing")
        with self.assertRaisesRegex(ValueError, "missing comparison"):
            contract.validate([replace(plan, steps=(replace(step, rules=("wire.frame", "wire.body")),))], rules)
        entry = {"rule": "api.required", "history": plan.name, "step": 2, "matched": False}
        open_checks, published = review_ledger.split([entry], rules)
        self.assertEqual(open_checks, [])
        self.assertEqual(published, [{**entry, "against": "api.missing"}])
        with self.assertRaises(ValueError):
            review_ledger.split([{**entry, "rule": "api.missing"}], rules)
