from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import socket_timeouts as model
from mongo80.terms import Long, ObjectId, Unsupported, Violation, check


VERSION = {"processId": ObjectId(bytes(12)), "counter": Long(4)}


def reply(first, pooled=False):
    command = {"hello": 1}
    if not first:
        command.update(topologyVersion=VERSION, maxAwaitTimeMS=Long(model.AWAIT))
    event = {"name": "hello", "database": "admin", "command": command}
    if pooled:
        event["operationId"] = Long(3)
    return {"success": True, "elapsedMS": Long(model.AWAIT), "events": [event],
            "reply": {"ok": 1, "isWritablePrimary": True, "topologyVersion": VERSION},
            **({"logs": []} if pooled else {})}


class SocketTimeoutTests(unittest.TestCase):
    def test_same_topology_before_and_after_wait(self):
        for pooled in (False, True):
            env = {}
            check(model.hello(pooled, first=True).expect, reply(True, pooled), env)
            expected = model.hello(pooled).expect
            value = reply(False, pooled)
            check(expected, value, env)
            for malformed in ({"elapsedMS": Long(model.SHORT)}, {"events": []},
                              {"reply": {**value["reply"], "topologyVersion": {**VERSION, "counter": Long(5)}}}):
                with self.assertRaises(Violation):
                    check(expected, {**value, **malformed}, env)
            bad = reply(False, pooled)
            bad["events"][0]["command"]["topologyVersion"] = {**VERSION, "processId": ObjectId(b"x" * 12)}
            with self.assertRaises(Violation):
                check(expected, bad, env)

    def test_timeout_requires_a_real_wait_and_stream_error(self):
        env = {}
        check(model.hello(False, first=True).expect, reply(True), env)
        expected = model.hello(False, timeout=True).expect
        observed = {"success": False, "events": reply(False)["events"], "elapsedMS": Long(model.SHORT),
                    "error": {"streamSocket": True, "message": "read timed out"}}
        check(expected, observed, env)
        for changed in ({"error": {"streamSocket": False, "message": "failed"}}, {"elapsedMS": Long(0)},
                        {"reply": {}}, {"success": True}, {"events": observed["events"] * 2}):
            with self.assertRaises(Violation):
                check(expected, {**observed, **changed}, env)

    def test_same_borrower_without_another_setter(self):
        for p in model.histories():
            uri = driver.connection_string(12345, p, None)
            self.assertIn("socketTimeoutMS=10000", uri)
            self.assertIn("retryReads=false", uri)
            calls = [s for s in p.steps if s.request["api"] == model.SETTER]
            self.assertEqual([s.request["socketMS"] for s in calls],
                             [model.SHORT] if p.pooled else [model.SHORT, model.LONG])
            if p.pooled:
                take, = [s for s in p.steps if s.request.get("checkReturn")]
                self.assertLess(p.steps.index(calls[0]), p.steps.index(take))
                with self.assertRaises(Violation):
                    check(take.expect, {**take.expect.fields, "sameClient": False}, {})
                self.assertEqual(p.steps[p.steps.index(take) + 1].command, "hello")

    def test_reject_unregistered_probe_before_start(self):
        p = model.program(True, True)
        setter, = [s for s in p.steps if s.request["api"] == model.SETTER]
        bad = replace(setter, request={**setter.request, "socketMS": 1})
        changed = replace(p, steps=tuple(bad if s is setter else s for s in p.steps))
        for plan in (changed, replace(p, pooled=1), replace(p, retry_reads=True)):
            with self.assertRaisesRegex(ValueError, "timeout"):
                driver.connection_string(12345, plan, None)
            with self.assertRaises(ValueError):
                contract.validate([plan], contract.rulebook(), "client")
        for n in (True, 1, 0, 90000):
            with self.assertRaises(Unsupported):
                model.setting(False, n)
