from collections import Counter
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import uri_disclosure as model
from mongo80.terms import Diagnostic, Unsupported, Violation, check
import sources


class Disclosure(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("uri_disclosure")
        cls.plans = model.histories(cls.rows)

    def test_release_inputs_and_no_external_uri(self):
        self.assertEqual(Counter(r["kind"] for r in self.rows), {"sentinel": 102, "input": 16, "argument": 6})
        self.assertEqual([*self.plans, *model.sensitive()], contract.local_cases()[model.SUITE])
        self.assertEqual(len(set(p.name for p in self.plans)), 124)
        for row, p in zip(self.rows, self.plans, strict=True):
            on, explicit, implicit, off = p.steps
            self.assertEqual((on.request["api"], off.request["api"]),
                             ("mongoc_log_trace_enable", "mongoc_log_trace_disable"))
            self.assertEqual([s.request["uri"] for s in (explicit, implicit)], [row["uri"]] * 2)
            self.assertTrue(0 < row["first"] <= row["last"])
        with patch.object(driver, "_invoke_direct") as invoke:
            p = self.plans[0]
            driver.invoke_uri_disclosure("adapter", p)
            invoke.assert_called_once_with("adapter", p, "--uri-disclosure", "URI disclosure observer")
            on, first, *tail = p.steps
            bad = replace(first, request={**first.request, "uri": "mongodb://other/"})
            with self.assertRaises(ValueError):
                driver.invoke_uri_disclosure("adapter", replace(p, steps=(on, bad, *tail)))
            with self.assertRaises(ValueError):
                driver.invoke_uri_prose("adapter", p)

    def test_every_log_even_on_success(self):
        explicit, implicit = self.plans[0].steps[1:3]
        for step in (explicit, implicit):
            for accepted in (False, True):
                warning = {"level": "warning", "text": "Error parsing URI"}
                result = {"accepted": accepted, "diagnostics": [warning]}
                if step is explicit and not accepted:
                    result.update(hasError=True, message="Invalid input", clientAccepted=False)
                check(step.expect, {"events": [], "result": result}, {})
                for text in self.rows[0]["exclude"]:
                    for level in ("warning", "error", "other"):
                        copy = {**result, "diagnostics": [warning, {"level": level, "text": text.swapcase()}]}
                        with self.assertRaises(Violation):
                            check(step.expect, {"events": [], "result": copy}, {})
                    if step is explicit and not accepted:
                        for bad in ({"message": text.lower()}, {"clientAccepted": True},
                                    {"hasError": False}, {"diagnostics": []}):
                            with self.assertRaises(Violation):
                                check(step.expect, {"events": [], "result": {**result, **bad}}, {})

    def test_no_empty_exclusions_or_silent_diagnostic_loss(self):
        for bad in ((), ("",), ("x", 0)):
            with self.assertRaises(Unsupported):
                Diagnostic(bad)
        for row in self.rows:
            term = Diagnostic(tuple(row["exclude"]))
            for bad in (None, "", *row["exclude"]):
                with self.assertRaises(Violation):
                    check(term, bad, {})
