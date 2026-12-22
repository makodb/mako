from dataclasses import replace
import unittest
from urllib.parse import parse_qs, urlparse

import contract
import contract_export
import driver
import native_links
import sources
from mongo80 import command_logs, private_logs, server_log_controls
from mongo80.terms import FreshPassword, Long, Unsupported, Violation, check


class PrivateLogs(unittest.TestCase):
    def test_only_the_named_filter_and_inert_probe_reach_the_server(self):
        programs = server_log_controls.histories()
        self.assertEqual(len(programs), 5)
        for p in programs:
            owner, arm, probe, off = p.steps
            command = server_log_controls.CASES[p.index]
            self.assertTrue(owner.request["defaultClient"])
            self.assertEqual([s.request["clientSlot"] for s in (arm, off)], [1, 1])
            body = probe.request["command"]
            self.assertEqual(next(iter(body)), command)
            if command in ("createUser", "updateUser"):
                self.assertEqual(body, {command: "filter_probe", "pwd": FreshPassword(), "roles": []})
            elif command == "authenticate":
                self.assertEqual(body, {command: 1, "mechanism": "MONGODB-X509", "user": "CN=contract"})
            else:
                import base64
                self.assertEqual(base64.b64decode(body["payload"]), b"inert")
                self.assertEqual(body.get("conversationId"), 0 if command == "saslContinue" else None)
            settings = arm.request["command"]["data"]
            self.assertEqual(settings["failCommands"], [command])
            self.assertIs(settings["closeConnection"], True)
            self.assertEqual("appName" in settings, command not in ("createUser", "updateUser"))
            options = parse_qs(urlparse(driver.connection_string(27131, p, None)).query)
            self.assertEqual(options["appName"], [private_logs.APPLICATION])
            start = {"phase": "started", "commandName": command, "requestId": Long(1)}
            failed = dict(start, phase="failed", streamSocket=True)
            attempts = probe.expect.fields["attemptEvents"]
            check(attempts, [start, failed], {})
            for bad in (dict(failed, requestId=Long(2)), dict(failed, streamSocket=False)):
                with self.assertRaises(Violation):
                    check(attempts, [start, bad], {})
            changed = replace(probe, request={**probe.request, "command": {command: "different"}})
            with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                driver.connection_string(27131, replace(p, steps=(owner, arm, changed, off)), None)

    def test_log_controls_reject_incomplete_or_retyped_arguments(self):
        for p in server_log_controls.histories():
            command = server_log_controls.CASES[p.index]
            body = dict(p.steps[2].request["command"])
            if "pwd" in body:
                body["pwd"] = "example"
            op = {"name": "runCommand", "object": "database", "expectError": {"isClientError": True},
                  "arguments": {"commandName": command, "command": body}}
            native_links.log_probe(op, p)
            op["arguments"]["command"] = {command: 1}
            with self.assertRaises((KeyError, ValueError)):
                native_links.log_probe(op, p)
            if "conversationId" in body:
                op["arguments"]["command"] = dict(body, conversationId=False)
                with self.assertRaises(ValueError):
                    native_links.log_probe(op, p)

    def test_peer_only_and_gate_assignments(self):
        names = {c.name for c in private_logs.CASES}
        indexed = [r for r in sources.rows("unified") if r["suite"] == private_logs.SUITE + ".json"]
        self.assertEqual(len(names), 14)
        self.assertEqual({r["testIndex"] for r in indexed if r["gate"] == "other-version"}, {6, 7})
        self.assertEqual(names, {r["history"] for r in indexed if r["gate"] == "candidate"})
        self.assertTrue(names.isdisjoint(p.name for p in contract.compile_plans("all")))
        for case in private_logs.CASES:
            plan, script = case.compile()
            with self.assertRaisesRegex(ValueError, "callback lifetime"):
                contract.validate([plan], contract.rulebook(), "client")
            exported = contract_export.publish(plan, contract.rulebook(), case, script)
            self.assertEqual(exported["driverPeer"]["handshake"], contract_export.term(case.greeting()))

    def test_handshake_scopes_failure_and_mutated_inputs_are_rejected(self):
        for case in private_logs.CASES:
            plan, _ = case.compile()
            options = parse_qs(urlparse(driver.connection_string(9876, plan, None)).query)
            self.assertEqual(options["appName"], [private_logs.APPLICATION])
            hello = case.greeting().fields["client"]
            check(hello, {"application": {"name": private_logs.APPLICATION}}, {})
            with self.assertRaises(Violation):
                check(hello, {"application": {"name": "other"}}, {})
            with self.assertRaises(Unsupported):
                replace(case, index=99).compile()

    def test_masking_when_applicable_and_plain_control(self):
        for case in private_logs.CASES:
            plan, script = case.compile()
            calls = [s for s in plan.steps if s.command]
            for call, (wire, reply) in zip(calls, script, strict=True):
                first, done = call.expect.fields["logs"]
                body = call.request["command"]
                check(wire["command"], body, {})
                if case.index < 14:
                    self.assertEqual(first["calls"][command_logs.DATA]["command"], "{}")
                    with self.assertRaises(Violation):
                        check(first["parsed"]["command"], body, {})
                    if case.index >= 12:
                        self.assertEqual(done["calls"][command_logs.DATA]["reply"], "{}")
                        with self.assertRaises(Violation):
                            check(done["parsed"]["reply"], reply, {})
                else:
                    check(first["parsed"]["command"], body, {})
                    check(done["parsed"]["reply"], reply, {})
                    with self.assertRaises(Violation):
                        check(done["parsed"]["reply"], {}, {})

    def test_network_error_retains_details_but_server_reply_hides_them(self):
        server, network = [], []
        for case in private_logs.CASES:
            if case.index >= 12:
                continue
            plan, script = case.compile()
            (_, response), = script
            call, = (s for s in plan.steps if s.command)
            done = call.expect.fields["logs"][1]
            failure = done["calls"][command_logs.DATA]["failure"]
            if case.close:
                self.assertIsNone(response)
                self.assertEqual(call.expect.fields["error"].fields["domain"], "other")
                network.append(failure)
            else:
                self.assertTrue(response["errmsg"])
                self.assertEqual(set(failure), set(private_logs.ALLOWED))
                server.append(failure)
        self.assertEqual((len(server), len(network)), (5, 5))
        for hidden, visible in zip(server, network, strict=True):
            check(hidden, {"code": 2, "codeName": "BadValue", "errorLabels": []}, {})
            check(visible, {"code": 2, "domain": 1, "message": "closed"}, {})
            with self.assertRaises(Violation):
                check(visible, {"code": 2, "domain": 1}, {})
            for key in ("message", "errmsg", "details", "payload"):
                with self.assertRaises(Violation):
                    check(hidden, {**hidden, key: "leak"}, {})

    def test_distinguish_failure_traffic_from_server_rejection(self):
        cases = {c.index: c for c in private_logs.CASES}
        for index in (0, 2, 4, 8, 10):
            _, rejection = cases[index].compile()
            _, closure = cases[index + 1].compile()
            self.assertIsNotNone(rejection[0][1])
            self.assertIsNone(closure[0][1])
            self.assertNotEqual(rejection[0][0]["command"], closure[0][0]["command"])
