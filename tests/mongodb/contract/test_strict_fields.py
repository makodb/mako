from copy import deepcopy
from dataclasses import replace
import json
import unittest

import contract
import sources
import strict_fields as strict
import strict_report as report


class StrictEvidence(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("declarations")
        cls.cases = {h.name: ("all", h) for family in contract.STRICT_FIELDS
                     for mode in (False, True) for h in family.histories(driver=mode)
                     if h.name.removeprefix("driver-").startswith(strict.PREFIXES)}
        cls.name = "api_read_field_count_fields"
        cls.missed = {(cls.name, 2), ("driver-api_cursor_field_term", 5)}
        cls.audit = strict.validate(cls.cases, cls.rows, cls.missed)
        probes = [{"history": h.name, "step": n, "rule": s.review.rule, "matched": name == cls.name}
                  for name, (_, h) in cls.cases.items() for n, s in enumerate(h.steps, 1)
                  if getattr(s, "review", None)]
        failures = [{"history": name, "step": n, "profile": "standalone", "command": cls.cases[name][1].steps[n-1].command}
                    for name, n in sorted(cls.missed)]
        cls.suites = [{"suite": "all", "target": "mongodb", "failures": failures, "publishedChecks": probes}]

    def result(self):
        return report.reconcile(self.audit, self.rows, set(self.cases), self.suites, cursor=True, count=True)

    def test_isolation_and_independent_control_failure(self):
        data = self.result()
        summary = report.summary(data)
        self.assertEqual(summary["stability"], {"stable": 232, "unstable": 141, "internal": 48})
        self.assertEqual((summary["paths"], summary["roots"]), (141, 90))
        self.assertEqual((summary["single"], summary["passedSingle"]), (87, 85))
        self.assertEqual((summary["siblings"], summary["passedSiblings"]), (3, 3))
        self.assertEqual((summary["histories"], summary["passedHistories"]), (208, 206))
        self.assertEqual((summary["trials"], summary["controls"]), (207, 207))
        self.assertEqual((summary["alternates"], summary["matchedAlternates"]), (22, 1))
        self.assertEqual(summary["steps"], sum(len(h.steps) for _, h in self.cases.values()))
        self.assertEqual([s["history"] for s in data["sites"] if s.get("alternate")], [self.name])
        self.assertEqual(sum(s["mode"] == "sequence" for s in data["sites"]), 18)
        self.assertEqual(len(data["commands"]), 27)
        self.assertEqual(data["generic"], {"stable": 20, "internal": 21, "unspecified": 19})
        self.assertEqual(self.result(), data)  # No enrichment of the recorded audit in place.

    def test_missing_witness_edited_verdict_and_wrong_claim(self):
        for action in ("control", "missed", "commands", "source", "type", "order"):
            data = deepcopy(self.audit)
            site, = [s for s in data["sites"] if s["history"] == self.name]
            if action == "control":
                site["control"] = 2
            elif action == "missed":
                site["missed"] = []
            elif action == "commands":
                site["commands"][0] = "find"
            elif action == "source":
                data["paths"][0]["line"] += 1
            elif action == "type":
                site["missed"] = [2.0]
            else:
                data["sites"].reverse()
            with self.assertRaises(ValueError):
                report.reconcile(data, self.rows, set(self.cases), self.suites, cursor=True, count=True)
        with self.assertRaises(ValueError):
            strict.evidence(self.rows, self.cases.keys() - {self.name}, set())

    def test_no_credit_without_the_correct_failure_and_comparison_locations(self):
        for action in ("wrong history", "wrong command", "wrong step", "extra failure", "missing alternate"):
            suites = deepcopy(self.suites)
            suite = suites[0]
            if action == "wrong history":
                suite["publishedChecks"][0]["history"] = self.name + "_other"
            elif action == "wrong command":
                suite["failures"][0]["command"] = "listCollections"
            elif action == "wrong step":
                suite["failures"][0]["step"] = 0
            elif action == "extra failure":
                suite["failures"].append(suite["failures"][0])
            else:
                suite["publishedChecks"].pop()
            with self.assertRaises(ValueError):
                report.reconcile(self.audit, self.rows, self.cases, suites, cursor=True, count=True)

    def test_prior_audits_without_metadata_or_cursor_comparisons(self):
        def snapshot(suites, *rules):
            data = {"commandEvidence": {"strictEvidence": self.audit}, "suites": suites}
            return report.snapshot(data, self.rows, set(self.cases), set(rules))

        self.assertEqual(snapshot(self.suites, "api.more_closed", "api.count_metadata"), self.result())
        with self.assertRaisesRegex(ValueError, "unexpected strict comparison"):
            snapshot(self.suites, "api.more_closed")
        earlier = deepcopy(self.suites)
        old = [p for p in earlier[0]["publishedChecks"] if not p["rule"].endswith(("count_metadata", "count_schema"))]
        earlier[0]["publishedChecks"] = old
        previous = report.reconcile(self.audit, self.rows, set(self.cases), earlier, cursor=True)
        self.assertEqual(snapshot(earlier, "api.more_closed"), previous)
        self.assertEqual(report.summary(previous)["alternates"], 16)
        with self.assertRaises(ValueError):
            report.reconcile(self.audit, self.rows, set(self.cases), earlier, cursor=True, count=True)
        with self.assertRaises(ValueError):
            report.reconcile(self.audit, self.rows, set(self.cases), self.suites, cursor=True)
        older = [p for p in earlier[0]["publishedChecks"] if "_cursor_field_" not in p["history"]]
        earlier[0]["publishedChecks"] = older
        historical = report.reconcile(self.audit, self.rows, set(self.cases), earlier)
        self.assertEqual(snapshot(earlier), historical)
        self.assertEqual(report.summary(historical)["alternates"], 8)
        with self.assertRaises(ValueError):
            report.reconcile(self.audit, self.rows, set(self.cases), earlier, cursor=True)
        with self.assertRaises(ValueError):
            report.reconcile(self.audit, self.rows, set(self.cases), self.suites)

    def test_reject_mutation_of_commands_and_encodings(self):
        for name in (self.name, "api_write_field_seq_insert_collectionUUID",
                     "api_encrypted_field_escCollection", "driver-api_cursor_field_term"):
            plan = deepcopy(self.cases[name][1])
            if name == self.name:
                plan.steps[2].request["skip"] = 1
            elif "seq_" in name:
                steps = list(plan.steps)
                steps[1] = replace(steps[1], sequence=None)
                plan = replace(plan, steps=tuple(steps))
            elif "encrypted" in name:
                plan.steps[1].request["encryptedFields"].pop("fields")
            else:
                plan.steps[3].expect.fields["events"][0]["command"].fields["apiStrict"] = False
            with self.assertRaises(ValueError):
                strict.validate({**self.cases, name: ("all", plan)}, self.rows, set())

    def test_markdown_links_only_to_pinned_declarations_and_witnesses(self):
        data = self.result()
        data.update(revision="a" * 40, source="https://example.org/release/", contract="b" * 64, auditSHA256="c" * 64)
        for i, s in enumerate(data["sites"], 1):
            s["line"] = i
        text = report.markdown(data)
        self.assertEqual(text.count("histories.sha256#L"), 208)
        self.assertEqual(text.count("https://example.org/release/src/"), 208 + 51)
        self.assertIn("87 have trials", text)
        self.assertIn("85 passed every", text)
        self.assertIn("priority", text)
        self.assertIn("matched | 2 |", text)
        self.assertEqual(data, json.loads(json.dumps(data)))
