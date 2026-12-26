"""Certificate status cache and two-client connection controls."""

from copy import deepcopy
from dataclasses import replace
from pathlib import Path
import unittest

from mongo80 import ocsp_paths as model
from mongo80.terms import check, Violation
import driver
import ocsp_target
import run


class StatusTests(unittest.TestCase):
    def setUp(self):
        self.key = model.CertID("sha1", b"issuer", b"key", 123)
        self.good = model.Record("good", 10, 20)

    def test_full_certificate_identifier_and_half_open_validity(self):
        cache = {}
        for key in (self.key, replace(self.key, algorithm="sha256"), replace(self.key, issuer_name_hash=b"other"),
                    replace(self.key, issuer_key_hash=b"other"), replace(self.key, serial=456)):
            cache = model.cache_after(cache, key, self.good, 10)
        self.assertEqual(len(cache), 5)
        self.assertEqual(model.cache_after({}, self.key, self.good, 9), {})
        self.assertEqual(model.cache_after(cache, self.key, self.good, 19), cache)
        self.assertEqual(model.cache_after(cache, self.key, self.good, 20), {})

    def test_only_conclusive_fresher_status_replaces_a_valid_entry(self):
        cache = {self.key: self.good}
        for status in (model.Record("unknown", 11, 30), model.Record("revoked", 11, 19),
                       model.Record("revoked", 11, 20), model.Record("good", 15, 40)):
            self.assertEqual(model.cache_after(cache, self.key, status, 14), cache)
        later = model.Record("revoked", 11, 21)
        self.assertEqual(model.cache_after(cache, self.key, later, 14), {self.key: later})
        self.assertEqual(cache, {self.key: self.good})

    def test_request_counts_and_ping_outcomes_are_independent(self):
        success = {"success": True, "reply": {"ok": 1}, "events": [
            {"name": "ping", "database": "admin", "command": {"ping": 1}}]}
        denied = {"success": False, "events": [], "error": {
            "revoked": True, "selectionFailure": True, "requiredStaple": False}}
        for case, plan in zip(model.CASES, model.histories(), strict=True):
            ping = denied if case == "revoked" else success
            count = 2 if case == "unknown" else 1
            sample = {"stapledStatus": None, "created": True, "pings": [ping, ping],
                      "statusRequests": count, "intermediateRequests": 0, "crlRequests": 0}
            records = [{"history": plan.name, "sample": sample}]
            ocsp_target.summarize(records, [plan], [(plan.name, 1, None)])
            for change in ({"pings": [ping, success if ping == denied else denied]}, {"created": False},
                           {"statusRequests": 3 - count}, {"crlRequests": 1}, {"intermediateRequests": 1},
                           {"stapledStatus": "good"}):
                with self.assertRaises(Violation):
                    check(plan.steps[0].expect, {**sample, **change}, {})
            with self.assertRaises(ValueError):
                ocsp_target.summarize([], [plan], [])
            with self.assertRaises(ValueError):
                ocsp_target.summarize(records, [plan], [])
            for bad in (False, -1, 1.0):
                with self.assertRaises(ValueError):
                    ocsp_target.validate(plan.steps[0], {**sample, "crlRequests": bad}, False)

    def test_ping_record_omits_sessions_and_failure_context(self):
        row = {"success": True, "reply": {"ok": 1, "extra": object()},
               "events": [{"name": "ping", "database": "admin", "command": {"ping": 1, "lsid": object()}}]}
        result = ocsp_target.ping_result(row)
        self.assertEqual(result["events"][0]["command"], {"ping": 1})
        self.assertEqual(result["reply"], {"ok": 1})
        self.assertFalse("error" in result)
        row = {"success": False, "events": [], "error": {"message": "local detail", "revoked": True}}
        self.assertNotIn("message", ocsp_target.ping_result(row)["error"])

    def test_only_internal_expansion_creates_a_second_client(self):
        cases = model.histories()
        self.assertEqual(len(list(run.deployments(cases))), 4)
        for plan in cases:
            calls = model.calls(plan)
            self.assertEqual([s.request.get("clientSlot") for s in calls.steps], [None, 1, 1])
            self.assertEqual(calls.steps[1].request["api"], "mongoc_client_new")
            self.assertFalse(model.registered(calls))
            bad = deepcopy(plan)
            bad.steps[0].request["ocspFixture"]["chain"] = 1
            with self.assertRaises(ValueError):
                driver.connection_string(27018, bad, Path("/test/transport/ca.pem"))
            with self.assertRaises(ValueError):
                list(run.deployments([bad]))
