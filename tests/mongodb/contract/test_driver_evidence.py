from collections import Counter
from copy import deepcopy
import unittest

import driver_evidence as evidence


def source(name, entries):
    items = [{"status": status, "lines": [i + 1], "rules": rules} for i, (status, rules) in enumerate(entries)]
    return {"source": name, "lines": list(range(1, len(entries) + 1)), "groups": items, "fenced": []}


class DriverEvidence(unittest.TestCase):
    def setUp(self):
        self.rules = {name: {} for name in ("always", "sometimes", "never", "unlinked")}
        self.gaps = {"sometimes": {"passed": 5}, "never": {"passed": 0}}
        self.docs = [
            source("x.md", [("case", ["always"]), ("case", ["sometimes"]), ("case", ["never"]),
                            ("partial", ["always", "never"]), ("open", ["always"])]),
            source("y.md", [("case", ["always", "sometimes"]), ("open", []), ("design", [])]),
        ]

    def test_scope_and_outcome_are_separate(self):
        stats, result, files, unique, missing = evidence.summarize(self.docs, self.rules, self.gaps)
        self.assertEqual(stats["entries"], 8)
        self.assertEqual(result["case"], Counter(all=1, some=2, none=1))
        self.assertEqual(result["partial"], Counter(some=1))
        self.assertEqual(result["open"], Counter(all=1, unlinked=1))
        self.assertEqual(files["x.md"]["case_none"], 1)
        self.assertEqual(unique, Counter(all=1, some=1, none=1))
        self.assertEqual(missing, [("x.md", self.docs[0]["groups"][2])])

    def test_invalid_or_missing_evidence_is_not_full_credit(self):
        for field in ("missing", "incomplete", "repeated", "unknown", "gap"):
            docs, gaps = deepcopy(self.docs), deepcopy(self.gaps)
            if field == "missing":
                docs[0]["groups"][0]["rules"] = []
            elif field == "incomplete":
                docs[0]["lines"].append(17)
            elif field == "repeated":
                docs[1]["source"] = docs[0]["source"]
            elif field == "unknown":
                docs[0]["groups"][0]["rules"] = ["unknown"]
            else:
                gaps["unknown"] = {"passed": 0}
            with self.subTest(field=field), self.assertRaises(ValueError):
                evidence.summarize(docs, self.rules, gaps)
