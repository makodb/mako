from copy import deepcopy
from dataclasses import replace
import json
import re
import unittest

import contract
import contract_export
import review_ledger
import sources


class ReviewTests(unittest.TestCase):
    def test_retained_checks_reconcile_to_the_published_group(self):
        data = review_ledger.audit(contract.rulebook())["retained"]
        path = sources.SPEC / "validation" / "bindings-rules.md"
        group = path.read_text().split("## No passing check, no decision link\n")[1].split("\n## ")[0]
        expected = {}
        for line in group.splitlines():
            if line.startswith("| [`"):
                key = line.split("`")[1]
                missed = re.search(r"\| 0 / (\d+) \| (steps|programs) \| `([^`]+)`", line)
                self.assertIsNotNone(missed, line)
                self.assertNotIn(key, expected)
                expected[key] = int(missed[1]), missed[3]
        self.assertEqual(len(expected), 22)
        self.assertEqual({k: (d["checks"], d["suite"]) for k, d in data.items()
                          if d["audit"] == "bindings"}, expected)

    def test_retained_never_replaces_initial_or_independent_questions(self):
        rules = contract.rulebook()
        data = json.loads((sources.SPEC / "reviews.json").read_text())
        key = "client.oidc_srv_uri"
        for delta in ({"checks": False}, {"checks": -1}, {"witness": "driver-local"},
                      {"related": [key]}, {"kind": "correction"}, {"reason": ""}):
            edited = deepcopy(data)
            edited["retained"][key].update(delta)
            with self.assertRaises(ValueError):
                review_ledger.audit(rules, edited)
        for target in ("api.required", "client.faas_service_only", "unknown"):
            edited = deepcopy(data)
            edited["retained"][target] = edited["retained"][key]
            with self.assertRaisesRegex(ValueError, "retained"):
                review_ledger.audit(rules, edited)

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
