from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import implicit_reads as model
from mongo80.terms import Binary, Long, Timestamp, Unsupported, Violation, check


ID = Binary(bytes.fromhex("b39d7190b9a749999b71c6abd45d21ec"), 4)


class ImplicitReadTests(unittest.TestCase):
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
