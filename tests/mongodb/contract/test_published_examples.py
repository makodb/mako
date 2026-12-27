"""Separate the ten literal examples from order-independent API requirements."""

from collections import Counter
from dataclasses import replace
import unittest

import contract
import run
import sources
from mongo80.client import PublishedCall
from mongo80.terms import Contains, Violation, check


class PublishedExamples(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans("published-examples")
        cls.calls = [(p, i, s) for p in cls.plans for i, s in enumerate(p.steps, 1) if type(s) is PublishedCall]

    def test_exactly_one_ground_example_per_claim(self):
        self.assertEqual((len(self.plans), len(self.calls)), (4, 10))
        self.assertEqual(Counter(s.command for _, _, s in self.calls), {"update": 1, "find": 5, "distinct": 4})
        for _, _, step in self.calls:
            self.assertFalse(list(contract.handles(step.example)))
            self.assertNotIn("example", step.request)
        rows, sites = sources.rows("unified"), sources.rows("assertions")
        for wrong in (self.plans[1:], [*self.plans, self.plans[0]]):
            with self.assertRaisesRegex(ValueError, "published example predicate"):
                contract.published_examples(wrong, rows, sites)

    def test_exact_and_reversed_snapshot_arrays(self):
        for plan, index, step in self.calls:
            if step.example_rule != "client.snapshot_example":
                continue
            find = step.command == "find"
            general = step.expect.fields["rows"] if find else step.expect.fields["reply"].fields["values"]
            ordered = step.example.fields["rows"] if find else step.example.fields["reply"].fields["values"]
            for sequence, match in ((ordered, True), (ordered[::-1], False)):
                check(general, sequence, {})
                actual = {"rows": sequence} if find else {"reply": {"values": sequence}}
                # Keep the real two predicates on the result field only.
                shape = {"rows": general} if find else {"reply": Contains({"values": general})}
                read = replace(step, expect=Contains(shape))
                passed, report = Counter(), run.empty_counts()
                run.check_public_result(plan, index, read, actual, {}, report, passed)
                result, = report["publishedExamples"]
                self.assertIs(result["matched"], match)
                self.assertEqual(passed[step.example_rule], int(match))
                self.assertEqual(passed["client.snapshot_program"], 1)
                self.assertNotIn("values", result)
                self.assertNotIn("rows", result)
            bad = {"rows": ordered[:-1]} if find else {"reply": {"values": ordered[:-1]}}
            report = run.empty_counts()
            with self.assertRaises(Violation):
                run.check_public_result(plan, index, read, bad, {}, report, Counter())
            self.assertEqual(report["publishedExamples"], [])

    def test_example_selects_one_complete_bulk_outcome(self):
        write, read = [s for _, _, s in self.calls if s.example_rule == "client.collection_example_choice"]
        replies = write.expect.fields["reply"]
        rows = read.expect.fields["rows"]
        for i in (0, 1):
            env = {}
            result, documents = replies.choices[i].fields, rows.choices[i]
            check(replies, result, env)
            check(rows, documents, env)
            if i == 0:
                check(write.example, {"reply": result}, {})
                check(read.example, {"rows": documents}, {})
            else:
                with self.assertRaises(Violation):
                    check(write.example, {"reply": result}, {})
                with self.assertRaises(Violation):
                    check(read.example, {"rows": documents}, {})

    def test_report_requires_every_selected_example_once(self):
        report = run.empty_counts()
        self.assertIsNone(run.example_verdict([], report))
        results = [{**run.example_site(p, i, s), "matched": True} for p, i, s in self.calls]
        report["publishedExamples"] = results
        self.assertEqual(run.example_verdict(self.plans, report), "matched")
        results[1]["matched"] = False
        self.assertEqual(run.example_verdict(self.plans, report), "different")
        results.pop()
        with self.assertRaises(ValueError):
            run.example_verdict(self.plans, report)
        report["failures"] = [{"history": self.plans[-1].name}]
        self.assertEqual(run.example_verdict(self.plans, report), "incomplete")
