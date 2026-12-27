import unittest

import contract
from mongo80 import redaction_cases as cases
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure, value
from mongo80.terms import Unsupported, Violation, check


class RedactionTests(unittest.TestCase):
    def test_root_remains_fixed_while_the_current_document_changes(self):
        docs = cases.tree()
        rules = set()
        result = pipeline(docs, cases.stage(cases.gate()), rules)
        self.assertTrue({"redact.prune", "redact.descend", "redact.keep"} <= rules)
        self.assertEqual(cases.tree(), docs)
        self.assertEqual([r["_id"] for r in result], [1, 3, 4])
        self.assertEqual(result[1], docs[2])
        self.assertEqual(result[2]["list"], [])
        self.assertNotIn("internal", result[0])
        self.assertEqual(result[0]["other"], {"level": 1, "n": 5})
        self.assertEqual(result[0]["list"], [0, None, *docs[0]["list"][3:]])
        with self.assertRaises(Violation):
            check(result, [docs[0], *result[1:]], {})

    def test_decisions_stop_at_the_selected_node(self):
        docs = [{"_id": 1, "child": {}}]
        for decision, answer in (("$$KEEP", docs), ("$$PRUNE", []), ("$$DESCEND", None)):
            expression = {"$cond": [{"$eq": ["$_id", 1]}, decision, 22]}
            if answer is None:
                with self.assertRaisesRegex(ExpressionFailure, "redact.action"):
                    pipeline(docs, cases.stage(expression), set())
            else:
                self.assertEqual(pipeline(docs, cases.stage(expression), set()), answer)
            with self.assertRaises(Unsupported):
                value(decision, docs[0], set())

    def test_tag_sets_count_without_imposing_order(self):
        result = pipeline(cases.tags(), cases.stage(cases.visible("$$labels")), set(), {"labels": ["y"]})
        self.assertEqual([r["_id"] for r in result], [1, 3])
        self.assertEqual(result[0]["parts"], [{"tags": ["y"], "v": 0}])
        self.assertEqual(result[1]["parts"], [{"tags": ["x", "y"]}])
