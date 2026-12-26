"""Test observable span fields independently of trace ids and event data."""

import unittest

from mongo80 import trace_fields as model
from mongo80.terms import Violation, check
from test_trace_prose import span
import trace_target


class TraceFields(unittest.TestCase):
    def setUp(self):
        self.host = span("c")
        self.host["name"] = "private-parent"
        self.operation = span("a", self.host, **{"db.operation.name": "find", "db.operation.summary": model.LABEL})
        self.operation.update(model.COMMON, kind="CLIENT", name=model.LABEL)
        self.command = span("b", self.operation, **{"db.command.name": "find", "db.query.summary": model.LABEL})
        self.command.update(model.COMMON, kind="CLIENT", name="find", **{"network.transport": "tcp",
                            "server.address": "127.0.0.1", "portValue": True, "portMatches": True,
                            "payload": True, "parsed": True, "sameDocument": True, "noMetadata": True,
                            "publicFields": True})
        self.sample = {"result": "ok", "commands": ["find"], "count": 0,
                       "spans": [self.command, self.operation, self.host]}

    def verify(self, name):
        actual = model.measure(name, self.sample)
        check(model.history(name).steps[0].expect, actual, {})
        return actual

    def test_exact_success_and_current_parent(self):
        for name in set(model.NAMES) - {"default"}:
            actual = self.verify(name)
            for field in ("operation", "command"):
                self.assertTrue({"trace", "parent", "id"}.isdisjoint(actual[field]))
        self.host["trace"] = "cd" * 16
        with self.assertRaises(Violation):
            self.verify("context")
        self.verify("operation")
        self.command["trace"] = "ef" * 16
        with self.assertRaises(Violation):
            self.verify("operation")

    def test_port_kind_and_payload_are_separate(self):
        for rule, field, keep in (("endpoint", "portMatches", "transport"), ("kind", "kind", "command"),
                                  ("document", "sameDocument", "omissions"),
                                  ("omissions", "noMetadata", "content"), ("content", "publicFields", "omissions")):
            value = self.command.pop(field)
            with self.assertRaises(Violation):
                self.verify(rule)
            self.verify(keep)
            self.command[field] = value

    def test_empty_read_excludes_zero_ids_and_spurious_errors(self):
        for row in (self.command, self.operation):
            for key in ("db.mongodb.cursor_id", "error.type", "exception.type", "eventType",
                        "db.response.status_code"):
                row[key] = "0"
                with self.assertRaises(Violation):
                    self.verify("success")
                del row[key]

    def test_default_requires_no_span_and_request_must_be_registered(self):
        with self.assertRaises(Violation):
            self.verify("default")
        self.sample["spans"] = []
        self.verify("default")
        req = model.history("context").steps[0].request
        with self.assertRaises(ValueError):
            trace_target.observe(1234, dict(req, host="other"), object())
