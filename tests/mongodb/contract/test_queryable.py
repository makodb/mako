from copy import deepcopy
from dataclasses import replace
import unittest

import driver
from mongo80 import queryable as q
from mongo80.terms import Binary, Kind, Violation, check
import obligations
import published_queryable as audit
import run
import sources


class QueryableTests(unittest.TestCase):
    def setUp(self):
        self.plan = q.bypass(sources.rows("qe_inputs"))

    def test_unified_source(self):
        (row, entry), = [(r, e) for r, e in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                         if audit.selected(r)]
        self.assertEqual(audit.linked(row), self.plan.name)
        obligations.check_case(row, entry)
        self.assertEqual(len(entry["sites"]), 8)
        for site in entry["sites"]:
            self.assertEqual(site["status"], "modeled")
            with self.assertRaises(ValueError):
                audit.disposition(row, dict(site, subject="unknown"))
        with self.assertRaises(ValueError):
            audit.linked(dict(row, gate="ordinary"))
        test, = audit.projection(self.plan)["tests"]
        self.assertEqual([e["commandStartedEvent"]["commandName"] for e in test["expectEvents"][0]["events"]],
                         ["listCollections", "insert", "find", "find"])
        changed = deepcopy(self.plan)
        changed.steps[-2].expect.fields["events"][1]["command"].fields["filter"]["name"] = "elsewhere"
        with self.assertRaises(ValueError):
            audit.projection(changed)

    def test_encrypted_application_and_raw_storage(self):
        write, application, storage = self.plan.steps[-3:]
        self.assertTrue(all(s.request["clientSlot"] == 1 for s in (*self.plan.steps[:4], storage)))
        self.assertTrue(all("clientSlot" not in s.request for s in self.plan.steps[4:-1]))
        self.assertTrue(Kind.ENCRYPTED.accepts(write.request["document"][q.INDEXED]))
        self.assertEqual(write.expect.fields["events"][-1]["command"].fields["encryptionInformation"],
                         q.schema(q.FIELDS))
        self.assertEqual([e["database"] for e in application.expect.fields["events"]], [q.DB, q.vault.DB, q.vault.DB])
        result = application.expect.fields["rows"]
        stored = storage.expect.fields["rows"]
        doc = {"_id": 1, q.INDEXED: "123", q.SAFE: [q.TAG]}
        raw = {**doc, q.INDEXED: Binary(b"sample", 6)}
        check(result, [doc], {})
        check(result, [{"_id": 1, q.INDEXED: "123"}], {})
        check(stored, [raw], {})
        for pattern, rows in ((result, [raw]), (result, [doc, doc]), (stored, [doc]),
                              (stored, [{**raw, q.SAFE: []}]), (stored, [{**raw, q.SAFE: [Binary(q.TAG.data, 6)]}])):
            with self.assertRaises(Violation):
                check(pattern, rows, {})
        for value in (b"sample", Binary(b"sample"), Binary(b"", 6), 6, None):
            self.assertFalse(Kind.ENCRYPTED.accepts(value))

    def test_require_private_replica_and_explicit_analysis_bypass(self):
        self.assertEqual(run.selected(q.SUITE, self.plan.name), [q.bootstrap(), self.plan])
        self.assertIn("127.0.0.1:30129", driver.connection_string(30129, self.plan, None))
        for key, value in (("bypassQueryAnalysis", False), ("bypassQueryAnalysis", 1),
                           ("providers", {"other": {}}), ("clientSlot", True)):
            plan = deepcopy(self.plan)
            step = next(s for s in plan.steps if key in s.request)
            step.request[key] = value
            with self.assertRaises(ValueError):
                driver.connection_string(30129, plan, None)
            with self.assertRaises(ValueError):
                list(run.deployments([q.bootstrap(), plan]))
        with self.assertRaises(ValueError):
            driver.connection_string(30129, replace(self.plan, profile=q.vault.PROFILE), None)
