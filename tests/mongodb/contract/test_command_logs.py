from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import published_logs
import sources
from mongo80 import apm, command_logs as logs
from mongo80.terms import Contains, Long, Unsupported, Violation, check


class CommandLogs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("command_logs")
        cls.plans = {(v["suite"], v["testIndex"]): p for v, p in
                     zip(cls.inputs, contract.compile_plans("command-logs"), strict=True)}

    def test_configuration_is_copied_before_log_getters_are_invoked(self):
        self.assertEqual(len(self.plans), 7)
        for vector in self.inputs:
            with self.assertRaises(Unsupported):
                logs.published({**vector, "expectLogMessages": []})
            plan = logs.published(vector)
            self.assertEqual(plan, self.plans[vector["suite"], vector["testIndex"]])
            install, clear = (s for s in plan.steps if s.request["api"] == logs.SET)
            self.assertTrue(clear.request["clear"])
            start = plan.steps.index(install) + 2
            self.assertEqual(plan.steps[start-1].request["api"], logs.OPTIONS + "destroy")
            for step in plan.steps[start:plan.steps.index(clear)]:
                self.assertTrue(step.request["observeLogs"])
                callbacks = step.expect.fields.get("callbacks", [])
                self.assertEqual(len(step.expect.fields["logs"]), len(callbacks))
                actual = [n for n in apm.getters(step) if n.startswith("mongoc_structured_log_")]
                self.assertEqual(len(actual), 6 * len(callbacks))

    def test_bulk_log_retains_one_operation_id_across_groups_and_failures(self):
        for i, labels in ((0, ["insert", "insert", "delete", "delete"]), (1, ["update", "update"])):
            plan = self.plans[logs.BULK, i]
            call, = (s for s in plan.steps if logs.GROUPS in s.rules)
            entries = [m["calls"][logs.DATA].fields for m in call.expect.fields["logs"]]
            self.assertEqual([f["commandName"] for f in entries], labels)
            self.assertEqual({f["operationId"].name for f in entries}, {"operation1"})
            self.assertEqual(len({f["requestId"].reference.name for f in entries}), len(entries) // 2)
            self.assertEqual(entries[-1]["message"], "Command failed" if i else "Command succeeded")
            for step in plan.steps:
                if "observeLogs" in step.request and step.command is None:
                    self.assertEqual(step.expect.fields["logs"], [])

    def test_log_order_and_identity_are_checked_against_callbacks(self):
        call, = (s for s in self.plans[logs.COMMAND, 0].steps if logs.OBSERVE in s.rules)
        first, done = (e["calls"][logs.DATA] for e in call.expect.fields["logs"])
        env = {"connection": Long(61), "request1": Long(8), "operation1": Long(91)}
        common = {"databaseName": "contract", "commandName": "ping", "requestId": 8, "operationId": Long(91),
                  "serverConnectionId": Long(61), "serverHost": "localhost", "serverPort": 27017}
        sent = {**common, "command": "{}", "message": "Command started"}
        reply = {**common, "durationMS": 1.1, "reply": "{}", "message": "Command succeeded"}
        check(first, sent, env)
        check(done, reply, env)
        for extra in ({"serverConnectionId": Long(62)}, {"serviceId": None}, {"requestId": 9},
                      {"operationId": Long(8)}, {"durationMS": -1.0}, {"durationMS": float("nan")}):
            with self.assertRaises(Violation):
                check(done, {**reply, **extra}, env)
        with self.assertRaises(Violation):
            check(first, reply, env)

    def test_driver_id_is_never_satisfied_by_the_server_id(self):
        cases = [(r, a["sites"]) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                 if r["suite"] == logs.ROOT + "driver-connection-id.json"]
        self.assertEqual(len(cases), 2)
        for row, sites in cases:
            self.assertEqual(row["runnerSkipLine"], 69)
            self.assertEqual([s["status"] for s in sites], ["modeled"] * 4)
            self.assertEqual([s["basis"] for s in sites[1:]], ["driverLogs"] * 3)
            plan = self.plans[logs.COMMAND, row["testIndex"]]
            self.assertEqual(row["history"], plan.name)
            call, = (s for s in plan.steps if logs.DRIVER in s.rules)
            for record in call.expect.fields["logs"]:
                data = record["calls"][logs.DATA].fields
                self.assertNotEqual(data["serverConnectionId"], data["driverConnectionId"])
                probe = {"driverConnectionId": data["driverConnectionId"]}
                for value in ({}, {"driverConnectionId": Long(61)}, {"driverConnectionId": 82}):
                    check(probe, value, {})
                for wrong in (True, "127.0.0.1:27017", None):
                    with self.assertRaises(Violation):
                        check(probe, {"driverConnectionId": wrong}, {})

    def test_failed_find_needs_error_and_no_reply(self):
        call, = (s for s in self.plans[logs.COMMAND, 1].steps if logs.OBSERVE in s.rules)
        _, failed = call.expect.fields["logs"]
        result = failed["calls"][logs.DATA]
        env = {"connection": Long(61), "request1": Long(8), "operation1": Long(91)}
        actual = {"databaseName": "contract", "commandName": "find", "requestId": 8, "operationId": Long(91),
                  "serverConnectionId": Long(61), "serverHost": "localhost", "serverPort": 27017,
                  "durationMS": 1, "message": "Command failed"}
        with self.assertRaises(Violation):
            check(result, actual, env)
        check(result, {**actual, "failure": {"ok": 0}}, env)
        with self.assertRaises(Violation):
            check(result, {**actual, "failure": {"ok": 0}, "reply": "{}"}, env)

    def test_match_as_document_distinguishes_closed_and_open_documents(self):
        call, = (s for s in self.plans[logs.SILENT, 0].steps if logs.UNACK in s.rules)
        first, done = call.expect.fields["logs"]
        check(first["parsed"]["command"], {"$db": "contract", "insert": call.request["collection"], "x": 3}, {})
        check(done["parsed"]["reply"], {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(done["parsed"]["reply"], {"ok": 1, "n": 1}, {})
        raw = {"component": "command", "level": "debug", "data": {"reply": {"$$matchAsDocument": {"ok": 1}}}}
        published_logs.audit_message(raw, done, "db", ("t", "c_t"))
        weak = {**done, "parsed": {"reply": Contains({"ok": 1})}}
        with self.assertRaises(ValueError):
            published_logs.audit_message(raw, weak, "db", ("t", "c_t"))

    def test_altered_callback_setup_is_rejected_offline(self):
        plan = self.plans[logs.COMMAND, 0]
        changed = deepcopy(plan)
        step = next(s for s in changed.steps if s.request["api"] == logs.OPTIONS + "set_max_document_length")
        step.request["length"] = 1
        with self.assertRaisesRegex(ValueError, "invalid callback lifetime"):
            contract.validate([changed], contract.rulebook(), "client")
        edited = replace(plan, steps=plan.steps[:-1])
        with self.assertRaisesRegex(ValueError, "invalid callback lifetime"):
            contract.validate([edited], contract.rulebook(), "client")
