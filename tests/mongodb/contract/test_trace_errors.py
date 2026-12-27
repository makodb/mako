import unittest

from mongo80 import trace_errors as errors
from mongo80.terms import Violation, check
from test_trace_prose import span
import trace_target


class ErrorAttributes(unittest.TestCase):
    def setUp(self):
        self.op = span("a", **{"db.operation.name": "find"})
        self.cmd = span("b", self.op, **{"db.command.name": "find"})
        self.sample = {"commands": ["find"], "spans": [self.cmd, self.op], "messages": [],
                       "code": 2, "result": "com.mongodb.MongoCommandException", "failedTypes": ["CommandFailure"]}
        for row, name in ((self.op, self.sample["result"]), (self.cmd, "CommandFailure")):
            row.update(eventType=name, message=True, stack=True)
            row["error.type"] = name
        self.cmd.update({"error.type": "2", "db.response.status_code": "2"})

    def verify(self, name):
        facts = errors.measure(name, self.sample)
        if name == "sensitive":
            facts["stored"] = True
        else:
            facts["faults"] = 1
        check(errors.history(name).steps[0].expect, facts, {})

    def test_server_error_uses_code_on_command_and_exception_on_operation(self):
        self.verify("server_code")
        self.verify("server_app")
        self.verify("server_record")
        self.cmd["error.type"] = self.cmd["eventType"]
        with self.assertRaises(Violation):
            self.verify("server_code")
        self.op["error.type"] = "2"
        with self.assertRaises(Violation):
            self.verify("server_app")
        self.cmd["stack"] = False
        with self.assertRaises(Violation):
            self.verify("server_record")

    def test_transport_has_no_server_status(self):
        self.sample.update(result="com.mongodb.MongoSocketReadException")
        self.op.update({"error.type": self.sample["result"], "eventType": self.sample["result"]})
        self.cmd["error.type"] = self.cmd["eventType"]
        with self.assertRaises(Violation):
            self.verify("network_command")
        del self.cmd["db.response.status_code"]
        for key in ("network_command", "network_record", "network_app"):
            self.verify(key)
        self.sample["failedTypes"] = []
        with self.assertRaises(Violation):
            self.verify("network_command")

    def test_successful_retry_does_not_carry_over_the_failed_attempt(self):
        for key in ("eventType", "error.type", "stack", "message"):
            del self.op[key]
        second = span("c", self.op, **{"db.command.name": "find"})
        self.cmd.update({"error.type": "91", "db.response.status_code": "91"})
        self.sample.update(result="ok", commands=["find", "find"], spans=[self.cmd, second, self.op])
        self.verify("retry_first")
        self.verify("retry_clean")
        for row in (second, self.op):
            row["error.type"] = "91"
            with self.assertRaises(Violation):
                self.verify("retry_clean")
            del row["error.type"]
        second["trace"] = "ae" * 16
        with self.assertRaises(Violation):
            self.verify("retry_first")

    def test_sensitive_command_requires_an_instrumented_control_and_both_empty_events(self):
        self.sample.update(result="ok", commands=["find", "updateUser"], hiddenStart=True,
                           hiddenReply=True, containsMarker=False)
        self.cmd["payload"] = True
        self.verify("sensitive")
        for key in ("hiddenStart", "hiddenReply", "containsMarker"):
            self.sample[key] = not self.sample[key]
            with self.assertRaises(Violation):
                self.verify("sensitive")
            self.sample[key] = not self.sample[key]
        self.sample["spans"].append(span("c", self.op, **{"db.command.name": "updateUser"}))
        with self.assertRaises(Violation):
            self.verify("sensitive")
        req = errors.history("sensitive").steps[0].request
        self.assertNotIn("secret", req)
        with self.assertRaises(ValueError):
            trace_target.observe(1234, dict(req, account="other"), object())
