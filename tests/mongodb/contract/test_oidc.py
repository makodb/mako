from copy import deepcopy
from dataclasses import replace
from unittest.mock import patch
import unittest

import bsoncodec
import driver
from mongo80 import apm, oidc as model
from mongo80.terms import Binary, Long, Violation, check
import obligations
import oidc_target as target
import published_oidc as audit
import run
import sources
import wire


class OIDCProtocol(unittest.TestCase):
    def test_six_cases_and_all_published_assertions(self):
        rows = [(r, e) for r, e in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if audit.selected(r)]
        self.assertEqual(len(rows), 6)
        self.assertEqual(sum(len(e["sites"]) for _, e in rows), 33)
        self.assertEqual([audit.linked(r) for r, _ in rows], model.published())
        for row, entry in rows:
            obligations.check_case(row, entry)
            for site in entry["sites"]:
                self.assertEqual(site["status"], "modeled")
                if site["subject"] == "failPoint":
                    self.assertEqual(site["serverHistory"], row["history"])
                with self.assertRaises(ValueError):
                    audit.disposition(row, dict(site, path="/tests/6/operations/0"))
            for change in (dict(gate="candidate"), dict(fileRequirements=[]), dict(testIndex=True)):
                with self.assertRaises(ValueError):
                    audit.linked(dict(row, **change))

    def test_no_direct_invocation_or_edited_configuration(self):
        plans = model.histories()
        self.assertEqual(list(run.deployments(plans)), [(model.PROFILE, [p]) for p in plans])
        wrong = deepcopy(plans[2])
        wrong.steps[-1].request["oidcControl"]["mode"]["times"] = True
        with patch("socket.socket") as start:
            for p in (replace(plans[2], retry_reads=True), wrong, replace(plans[4], steps=plans[4].steps[:-1])):
                with self.assertRaises(ValueError):
                    target.observe(None, 31325, p)
                with self.assertRaises(ValueError):
                    list(run.deployments([p]))
            for port in (None, 0, 65536, True, "outside"):
                with self.assertRaises(ValueError):
                    target.observe(None, port, plans[0])
            with self.assertRaises(ValueError):
                driver.connection_string(31325, plans[0], None)
            start.assert_not_called()

    def test_only_the_test_payload_at_the_correct_step(self):
        fixed = bsoncodec.encode({"jwt": "local-protocol-fixture-1"})
        doc = {"saslStart": 1, "mechanism": model.LOGIN, "payload": Binary(fixed), "$db": "$external"}
        target.credential(doc, 1, False)
        for bad in (dict(doc, payload=Binary(fixed, 6)), dict(doc, mechanism="X"), {**doc, "$db": model.DB},
                    dict(doc, saslStart=True)):
            with self.assertRaises(Violation):
                target.credential(bad, 1, False)
        with self.assertRaises(Violation):
            target.credential(doc, 2, False)
        with self.assertRaises(Violation):
            target.credential(doc, 1, True)

    def test_never_accept_a_second_document_or_unacknowledged_message(self):
        doc = {**model.INSERT, "$db": model.DB}
        self.assertEqual(target.parse_request(wire.frame(3, doc)), doc)
        with self.assertRaises(Violation):
            target.parse_request(wire.frame(3, doc, flags=2))
        self.assertEqual(target.parse_request(wire.frame(3, doc, "documents")), doc)
        with self.assertRaises(Violation):
            target.parse_request(wire.frame(3, dict(doc, documents=[model.DOC, model.DOC]), "documents"))

    def test_credential_cache_and_protocol_order(self):
        retry = model.program(2).steps[-1].expect.fields
        self.assertEqual(retry["oidcWire"], ["hello", "saslStart", "find", "saslStart", "find"])
        self.assertEqual([x["index"] for x in retry["oidcCallbacks"]], [1, 2])
        with self.assertRaises(Violation):
            check(retry["oidcWire"], ["hello", "saslStart", "find", "hello", "saslStart", "find"], {})
        first, second = [s.expect.fields for s in model.program(4).steps[-2:]]
        self.assertEqual(first["stored"], [])
        self.assertEqual(second["stored"], [model.DOC])
        self.assertEqual(second["oidcCallbacks"], [])
        self.assertEqual(second["control"]["activated"], 0)
        with self.assertRaises(Violation):
            check(second["oidcWire"], ["hello", "saslStart", "insert"], {})
        uncached = model.program(5).steps[-1].expect.fields
        self.assertEqual(uncached["events"], [])
        self.assertEqual(uncached["error"].fields["code"], 18)

    def test_reauth_failure_and_success_pair_with_their_own_start(self):
        phases = model.program(3).steps[-1].expect.fields["oidcAttempts"]
        rows = [{"phase": "started", "commandName": "insert", "requestId": Long(1)},
                {"phase": "failed", "commandName": "insert", "requestId": Long(1),
                 "failure": {"ok": 0.0, "code": 391, "errmsg": "reauthenticate"}},
                {"phase": "started", "commandName": "insert", "requestId": Long(2)},
                {"phase": "succeeded", "commandName": "insert", "requestId": Long(2)}]
        check(phases, rows, {})
        with self.assertRaises(Violation):
            check(phases, rows[2:], {})
        with self.assertRaises(Violation):
            check(phases, [*rows[:-1], dict(rows[-1], requestId=Long(1))], {})

    def test_explicit_coverage_of_each_oidc_header_symbol(self):
        all_steps = [s for p in model.histories() for s in p.steps]
        called = {s.request["api"] for s in all_steps} | {a for s in all_steps for a in apm.getters(s)}
        declared = {row["name"] for row in sources.rows("functions") if row["header"] == "mongoc-oidc-callback.h"}
        self.assertEqual(len(declared), 16)
        self.assertEqual({a for a in called if a.startswith(model.PREFIX)}, declared)
        self.assertTrue({model.CLIENT, model.POOL} <= called)
        self.assertEqual(model.cancellation(True).steps[-1].expect.fields["oidcWire"], ["hello"])
        self.assertTrue(model.cancellation(False).steps[-1].expect.fields["success"])
