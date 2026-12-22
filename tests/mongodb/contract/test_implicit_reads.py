from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import implicit_reads as model, server_implicit
from mongo80.terms import Binary, Long, Timestamp, Unsupported, Violation, check


ID = Binary(bytes.fromhex("b39d7190b9a749999b71c6abd45d21ec"), 4)


class ImplicitReadTests(unittest.TestCase):
    def test_real_fault_keeps_the_same_session_and_read_level(self):
        for case in model.CASES:
            plan = server_implicit.read(case)
            actor, seed, install, call, off = plan.steps
            self.assertTrue(plan.retry_reads)
            self.assertEqual(actor.request["clientSlot"], seed.request["clientSlot"])
            self.assertEqual(seed.request["database"], case.database)
            self.assertNotIn("clientSlot", install.request)
            self.assertNotIn("clientSlot", off.request)
            self.assertEqual(install.request["command"]["data"]["errorCode"], case.code)
            self.assertEqual(call.request.get("collectionReadConcern"), case.level)
            first, second = call.expect.fields["events"]
            body = {"find": case.collection, "filter": case.source()[1], "lsid": {"id": ID}}
            if case.level:
                body["readConcern"] = {"level": case.level}
            env = {}
            check(first["command"], body, env)
            check(second["command"], body, env)
            invalid = {**body.get("readConcern", {}), "afterClusterTime": Timestamp(123)}
            with self.assertRaises(Violation):
                check(second["command"], {**body, "readConcern": invalid}, env)
            a, failed, b, done = call.expect.fields["attemptEvents"]
            self.assertEqual(a["requestId"].name, failed["requestId"].name)
            self.assertEqual(b["requestId"].name, done["requestId"].name)
            self.assertEqual(failed["failure"].fields["code"], case.code)
            cursor = done["reply"].fields["cursor"]
            self.assertEqual(cursor.fields["firstBatch"], call.expect.fields["rows"])

    def test_concern_failure_has_two_successful_command_events_and_one_effect(self):
        plan = server_implicit.concern()
        self.assertTrue(plan.retry_writes)
        self.assertEqual(plan.owner, "client")
        action = plan.steps[3]
        a, first, b, last = action.expect.fields["attemptEvents"]
        self.assertEqual([e["phase"] for e in (a, first, b, last)], ["started", "succeeded"] * 2)
        reply = {"ok": 1, "n": 1}
        failure = {**reply, "writeConcernError": {"code": 91}, "errorLabels": ["RetryableWriteError"]}
        check(first["reply"], failure, {})
        check(last["reply"], reply, {})
        with self.assertRaises(Violation):
            check(last["reply"], failure, {})
        with self.assertRaises(Violation):
            check(first["reply"], reply, {})
        start, retry = [item["command"].fields for item in action.expect.fields["events"]]
        self.assertNotIn("ordered", action.request.get("opts", {}))
        self.assertIs(start["ordered"], True)
        self.assertIs(retry["ordered"], True)
        self.assertEqual(start["txnNumber"].name, retry["txnNumber"].name)
        self.assertEqual(start["lsid"]["id"].name, retry["lsid"]["id"].name)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": 1, "x": 11}, {"_id": 2, "x": 22}])

    def test_retries_are_private_and_source_linked(self):
        names = {case.name for case in model.CASES}
        self.assertEqual(len(names), 5)
        self.assertTrue(names <= contract.driver_cases(contract.rulebook())["cases"].keys())
        rows = [r for r in sources.rows("unified") if r.get("history") in names]
        self.assertEqual({r["history"] for r in rows}, names)
        self.assertTrue(all(r["gate"] == "candidate" and r["operations"] == ["failPoint", "find"] for r in rows))
        self.assertEqual(sum(r["suite"].startswith("sessions/") for r in rows), 3)

    def test_operation_time_is_not_propagated_into_the_retry(self):
        for case in model.CASES:
            plan, ((first, error), (again, reply), (last, _)) = case.compile()
            self.assertTrue(plan.retry_reads)
            self.assertFalse(plan.retry_writes)
            self.assertEqual(plan.steps[0].request.get("collectionReadConcern"), case.level)
            self.assertEqual(error["code"], case.code)
            self.assertIsInstance(error["operationTime"], Timestamp)
            self.assertEqual(reply["cursor"]["id"], Long(0))
            self.assertEqual(reply["cursor"]["firstBatch"], plan.steps[0].expect.fields["rows"])
            self.assertEqual([first, again], plan.steps[0].expect.fields["events"])
            body = {"find": case.collection, "filter": case.source()[1], "lsid": {"id": ID}}
            if case.level:
                body["readConcern"] = {"level": case.level}
            env = {}
            check(first["command"], body, env)
            check(again["command"], body, env)
            check(last["command"], {"endSessions": [body["lsid"]]}, env)
            after = {**body.get("readConcern", {}), "afterClusterTime": error["operationTime"]}
            for change in ({"readConcern": after}, {"txnNumber": Long(1)}, {"lsid": {"id": Binary(b"x" * 16, 4)}}):
                with self.assertRaises(Violation):
                    check(again["command"], {**body, **change}, env)

    def test_shutdown_is_the_only_scheduled_disconnect(self):
        for case in model.CASES:
            if case.code == 11600:
                self.assertEqual(case.reconnect()["after"], 1)
                self.assertNotEqual(case.reconnect()["limits"]["connectionId"], case.hello()["connectionId"])
            else:
                self.assertIsNone(case.reconnect())
            with self.assertRaises(Unsupported):
                replace(case, code=50).compile()
