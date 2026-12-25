from copy import deepcopy
from pathlib import Path
import unittest

from mongo80 import command_logs, selection_logs, trace_conditions as gated, trace_prose as model, trace_samples
from mongo80.terms import Contains, Unsupported, Violation, check
import java_observer
import sources
import trace_target


TRACE = "ab" * 16
ZERO = "00" * 8


def span(key, parent=None, **tags):
    return {"name": key, "id": key * 16, "trace": TRACE, "parent": parent["id"] if parent else ZERO, **tags}


def log(event, current=None, *, after=False):
    return {"event": event, "id": current["id"] if current else ZERO,
            "trace": current["trace"] if current else ZERO * 2, "after": after,
            "log": "org.mongodb.driver.cluster"}


class TraceTests(unittest.TestCase):
    def setUp(self):
        self.operation = span("a", **{"db.operation.name": "find"})
        self.command = span("b", self.operation, **{"db.command.name": "find"})
        self.sample = {"commands": ["find"], "spans": [self.command, self.operation], "messages": [], "result": "ok"}

    def test_prose_cases_and_prerequisites(self):
        rows = sources.rows("trace_prose")
        self.assertEqual([r["case"] for r in rows], list(range(1, 16)))
        self.assertEqual([r["case"] for r in rows if not r["histories"]], [7, 8, 9, 14, 15])
        self.assertCountEqual([name for r in rows for name in r["histories"]], [p.name for p in model.histories()])
        self.assertTrue(all(row["requires"] for row in rows if not row["histories"]))
        self.assertEqual(rows[13]["controls"], [command_logs.OBSERVE, selection_logs.CHOSEN, selection_logs.REJECT])
        versions = {entry["name"]: entry["version"] for entry in java_observer.identity()}
        self.assertEqual(versions["mongodb-driver-sync"], "5.17.0")
        self.assertEqual(len(versions), len(java_observer.PACKAGES))

    def test_reject_unregistered_request_or_environment_before_start(self):
        req = model.history("retry").steps[0].request
        for port in (0, True, "1234", 65536):
            with self.assertRaises(ValueError):
                trace_target.observe(port, req, Path("java"))
        with self.assertRaises(ValueError):
            trace_target.observe(1234, dict(req, database="other"), Path("java"))
        with self.assertRaises(ValueError):
            java_observer.execute(Path("java"), 1234, req, {"other": "argument"})

    def test_payload_and_tracing_controls(self):
        def run(name):
            check(model.history(name).steps[0].expect, trace_samples.measure(name, self.sample), {})
        run("registered")
        run("on")
        run("omitted")
        for case in ("payload", "explicit", "off"):
            with self.assertRaises(Violation):
                run(case)
        self.command["payload"] = True
        run("payload")
        with self.assertRaises(Violation):
            run("omitted")
        self.sample["spans"] = []
        run("off")
        with self.assertRaises(Violation):
            run("on")

    def test_one_get_more_and_two_operation_children(self):
        txn = dict(span("c"), name="transaction")
        self.operation.update(parent=txn["id"])
        more = span("d", txn, **{"db.operation.name": "getMore", "db.mongodb.cursor_id": "91"})
        sent = span("e", more, **{"db.command.name": "getMore", "db.mongodb.cursor_id": "91"})
        self.sample["spans"].extend([txn, more, sent])
        self.sample.update(before="91", request="91", reply="0", count=3, commands=["find", "getMore"])
        read = lambda: trace_samples.measure("cursor", self.sample)
        check(model.history("cursor").steps[0].expect, read(), {})
        self.assertTrue(read()["siblings"])
        more["parent"] = self.operation["id"]
        self.assertFalse(read()["siblings"])
        more["db.mongodb.cursor_id"] = "0"
        self.assertFalse(read()["operationCursor"])
        check(model.history("command_cursor").steps[0].expect, read(), {})
        self.sample["request"] = "92"
        self.assertFalse(read()["commandCursor"])

    def test_error_class_is_local_to_each_span(self):
        self.command.update({"exception.type": "Net", "error.type": "Net"})
        self.operation.update({"eventType": "Read", "error.type": "Read"})
        self.sample.update(result="com.mongodb.MongoSocketReadException", code=-2)
        read = lambda: trace_samples.measure("network", self.sample)
        self.assertTrue(read()["commandError"] and read()["operationError"])
        self.operation["error.type"] = "Net"
        self.assertFalse(read()["operationError"])
        self.command["db.response.status_code"] = "2"
        self.operation.update({"eventType": "2", "error.type": "2"})
        self.assertFalse(read()["operationError"])
        self.command["eventType"] = "Different"
        self.assertFalse(read()["commandError"])

    def test_log_correlation_is_ordered(self):
        retry = span("c", self.operation, **{"db.command.name": "find"})
        self.sample["spans"].append(retry)
        self.sample.update(commands=["find", "find"],
                           messages=[log("find-started", self.command), log("find-failed", self.command),
                                     log("find-started", retry), log("find-succeeded", retry)])
        step = model.history("retry").steps[0]
        def verify():
            check(step.expect, dict(trace_samples.measure("retry", self.sample), faults=1), {})
        verify()
        for wrong in (self.operation, self.command, dict(retry, trace="cd" * 16)):
            self.sample["messages"][-1] = log("find-succeeded", wrong)
            with self.assertRaises(Violation):
                verify()
        retry["id"] = self.command["id"]
        with self.assertRaises(Unsupported):
            verify()

    def test_transaction_operation_and_command_are_distinct(self):
        txn = dict(span("c"), name="transaction")
        self.operation.update({"db.operation.name": "insert", "parent": txn["id"]})
        self.command["db.command.name"] = "insert"
        self.sample["spans"].append(txn)
        self.sample.update(commands=["insert", "commitTransaction"],
                           messages=[log(label, self.operation) for label in model.INSERT_LOGS])
        self.sample["messages"].extend([log("insert-started", self.command), log("insert-succeeded", self.command)])
        def verify():
            check(model.history("transaction").steps[0].expect,
                  dict(trace_samples.measure("transaction", self.sample), stored=[{"_id": 1}]), {})
        verify()
        self.sample["messages"][0] = log(model.INSERT_LOGS[0], txn)
        with self.assertRaises(Violation):
            verify()

    def test_heartbeat_must_follow_completion(self):
        self.operation["db.operation.name"] = self.command["db.command.name"] = "insert"
        self.sample["messages"] = [log("Heartbeat succeeded")]
        read = lambda: trace_samples.measure("monitor", self.sample)
        self.assertFalse(read()["heartbeat"])
        self.sample["messages"].append(log("Heartbeat succeeded", after=True))
        self.assertTrue(read()["heartbeat"] and read()["isolated"])
        self.sample["messages"].append(log("other", self.command, after=True))
        self.assertFalse(read()["isolated"])

    def test_server_join_is_conditional_and_per_attempt(self):
        command = dict(self.command, **{"db.command.name": "insert"})
        server = dict(span("c", command), name="insert")
        self.assertTrue(gated.joined(7, [command], [server]))
        self.assertFalse(gated.joined(7, [command], [dict(server, parent=self.operation["id"])]))
        retry = dict(self.command, id="c" * 16)
        rows = [dict(span("d", self.command), name="find"), dict(span("e", retry), name="find")]
        self.assertTrue(gated.joined(8, [self.command, retry], rows))
        self.assertFalse(gated.joined(8, [self.command, retry], [rows[0]] * 2))
        self.assertFalse(gated.joined(9, [self.command], []))
        self.assertTrue(gated.joined(9, [self.command], rows + [{"trace": "cd" * 16, "name": "hello"}]))
        self.assertFalse(gated.joined(9, [self.command], rows + [{"trace": TRACE, "name": "isMaster"}]))

    def test_managed_fields_and_callback_context_are_distinct(self):
        logs = [{"event": label} for label in ["insert-started", "insert-succeeded", *model.INSERT_LOGS]]
        self.assertTrue(gated.managed(14, logs))
        for field in command_logs.CONTEXT:
            changed = deepcopy(logs)
            changed[0][field] = None
            self.assertFalse(gated.managed(14, changed))
        for flags in ("01", "00"):
            for i, message in enumerate(logs):
                message.update(trace_id=TRACE, span_id=(self.command if i < 2 else self.operation)["id"],
                               trace_flags=flags)
            self.assertTrue(gated.managed(14, logs, self.operation, self.command, flags))
            logs[1]["span_id"] = self.operation["id"]
            self.assertFalse(gated.managed(14, logs, self.operation, self.command, flags))
        self.assertFalse(gated.managed(15, logs, self.operation, self.command))
        for row in logs[:2]:
            row.update(currentTrace=TRACE, currentSpan=self.command["id"])
        self.assertTrue(gated.managed(15, logs, self.operation, self.command))

    def test_context_omission_checks_key_presence(self):
        data = selection_logs.entry(selection_logs.BEGIN, "insert", None)["calls"][command_logs.DATA]
        self.assertIsInstance(data, Contains)
        self.assertEqual(data.absent, command_logs.CONTEXT)
