from collections import Counter
import unittest

import contract
from mongo80 import uri_typed as model
from mongo80.terms import OmitSpelling, Unsupported, Violation, check
import sources


class UriTyped(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("uri_typed")
        cls.plans = model.histories(cls.rows)

    def test_case_sensitive_spelling(self):
        self.assertEqual(contract.local_cases()[model.SUITE], self.plans)
        self.assertEqual(Counter(row["kind"] for row in self.rows), {"typed": 13, "integer": 2, "position": 8})
        self.assertEqual((len(self.plans), sum(len(p.steps) for p in self.plans)), (25, 49))
        for row, plan in zip(self.rows[:13], self.plans[:13], strict=True):
            error, warn = plan.steps
            self.assertEqual(error.request["uri"], row["uri"])
            self.assertFalse(error.expect.fields["success"])
            phrase = error.expect.fields["message"]
            captured = "error " + row["fragment"]
            check(phrase, captured, {})
            logs = warn.expect.fields["diagnostics"]
            check(logs, [{"level": "warning", "text": captured}], {})
            with self.assertRaises(Violation):
                check(phrase, captured + row["exclude"], {})
            with self.assertRaises(Violation):
                check(logs, [{"level": "warning", "text": captured}, {"level": "other", "text": row["exclude"]}], {})
        check(OmitSpelling("pLaIn"), "PLAIN", {})
        with self.assertRaises(Unsupported):
            OmitSpelling("")

    def test_original_indices_and_mechanism_value(self):
        rows = [r for r in self.rows if r["kind"] == "position"]
        self.assertEqual([r["fragment"] for r in rows[:7]],
                         ["query position " + str(i) for i in (0, 10, 10, 10, 11, 11, 15)])
        self.assertIn("appname=€😀", rows[4]["uri"])
        self.assertIn("appname=e\u0301", rows[5]["uri"])
        with self.assertRaises(Unsupported):
            model.warning({**rows[5], "fragment": "query position 10"})
        self.assertEqual(self.plans[-2].steps[1].expect.fields["value"], "sCrAm-ShA-256")
