from copy import deepcopy
import unittest

from mongo80 import key_vault as v, vault_explicit as model
from mongo80.terms import Binary, Unsupported, Violation, check
import obligations
import published_explicit as audit
import sources


class ExplicitTests(unittest.TestCase):
    def setUp(self):
        self.rows = sources.rows("vault_keys")

    def test_only_local_cases_are_enabled(self):
        rows = [(r, e) for r, e in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if audit.selected(r)]
        self.assertEqual(len(rows), 10)
        self.assertEqual(sum(len(e["sites"]) for _, e in rows), 30)
        for r, e in rows:
            self.assertEqual(audit.linked(r), r["history"])
            obligations.check_case(r, e)
            for s in e["sites"]:
                self.assertEqual(s["status"], "modeled")
                with self.assertRaises(ValueError):
                    audit.disposition(r, dict(s, subject="other"))
            with self.assertRaises(ValueError):
                audit.linked(dict(r, testIndex=True))
        for p in model.histories(self.rows):
            configured, = [s.request["providers"] for s in p.steps if "providers" in s.request]
            label, = configured
            self.assertIn(label, ["local", model.ALT, model.SECOND])
            self.assertEqual(len(configured[label]["key"].data), 96)
            for s in p.steps:
                if "provider" in s.request:
                    self.assertEqual(s.request["provider"], label)

    def test_short_input_never_inserts_or_returns_an_id(self):
        row, = self.rows
        invalid = model.program(row, model.CREATE, 10)
        attempt, = [s for s in invalid.steps if model.BAD in s.rules]
        result = {"events": [], "success": False, "clientEncryptionError": True}
        check(attempt.expect, result, {})
        for altered in (dict(result, id=None), dict(result, clientEncryptionError=False), dict(result, events=[{}])):
            with self.assertRaises(Violation):
                check(attempt.expect, altered, {})
        wrong = deepcopy(row)
        wrong["custom"].reverse()
        for i in (9, 10):
            with self.assertRaises(Unsupported):
                model.program(wrong, model.CREATE, i)

    def test_omitted_empty_single_and_multiple_aliases(self):
        row, = self.rows
        for i, expected in enumerate((None, [], [v.PRIMARY], ["abc", "def"]), 5):
            plan = model.program(row, model.CREATE, i)
            inputs = [s.request[v.NAMES] for s in plan.steps if v.NAMES in s.request]
            self.assertEqual(inputs, [] if expected is None else [expected])
            insert, = (s for s in plan.steps if s.command == "insert")
            event, = insert.expect.fields["events"]
            doc, = event["command"].fields["documents"]
            if not expected:
                self.assertNotIn(v.NAMES, doc)
            else:
                check(doc[v.NAMES], expected[::-1], {})
                with self.assertRaises(Violation):
                    check(doc[v.NAMES], expected + expected, {})

    def test_exact_vector_and_cache_eviction(self):
        row, = self.rows
        encrypt, = [s for s in model.program(row, model.EXPLICIT, 0).steps if s.command == "find"]
        decrypt, = [s for s in model.program(row, model.EXPLICIT, 1).steps if s.command == "find"]
        value = decrypt.request["value"]
        check(encrypt.expect.fields["value"], value, {})
        with self.assertRaises(Violation):
            check(encrypt.expect.fields["value"], Binary(value.data, 0), {})
        for ms in (0, 1):
            calls = [s for s in model.cache(row[model.CACHE], ms) if s.request["api"] == v.PREFIX + "decrypt"]
            self.assertEqual([len(s.expect.fields["events"]) for s in calls], [1, ms])
            self.assertEqual([s.expect.fields["value"] for s in calls], ["foobar", "foobar"])
            self.assertEqual(calls[0].request, calls[1].request)
