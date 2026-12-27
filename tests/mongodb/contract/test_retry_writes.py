from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import loss
import published_retry_writes as published
import sources
from mongo80 import retry_writes as model
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class RetryWrites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {(r["suite"], r["testIndex"]): model.compile_program(r)
                     for r in sources.rows("retry_writes")}

    def test_lost_preimage_and_once_only_effect(self):
        plan = self.plans["findOneAndUpdate", 0]
        effects = plan.steps[-2].expect.fields
        reply, = effects["lostWriteReplies"]
        self.assertEqual(reply.fields["value"], {"_id": 1, "x": 11})
        self.assertEqual(effects["reply"], reply)
        self.assertEqual(plan.steps[-1].expect.fields["rows"][0], {"_id": 1, "x": 12})
        self.assertEqual(self.plans["findOneAndDelete", 0].steps[-1].expect.fields["rows"], [{"_id": 2, "x": 22}])

    def test_implicit_reuse_checks_bson_width_and_value(self):
        call = self.plans["insertOne", 0].steps[-2]
        first, retry = [event["command"] for event in call.expect.fields["events"]]
        uuid = Binary(bytes.fromhex("11223344556647778899aabbccddeeff"), 4)
        cmd = {**first.fields, "lsid": {"id": uuid}, "txnNumber": Long(3)}
        bindings = {}
        check(first, cmd, bindings)
        check(retry, cmd, bindings)
        for patch in ({"txnNumber": Long(4)}, {"txnNumber": 3}, {"autocommit": False},
                      {"lsid": {"id": Binary(bytes.fromhex("01223344556647778899aabbccddeeff"), 4)}}):
            with self.assertRaises(Violation):
                check(retry, {**cmd, **patch}, bindings)
        with self.assertRaises(Violation):
            check(first, {**cmd, "txnNumber": Long(0)}, {})

    def test_retry_budget_rollback_and_upsert(self):
        for i in range(3, 6):
            plan = self.plans["updateOne", i]
            call = plan.steps[-2]
            self.assertEqual(len(call.expect.fields["events"]), 2)
            rows = plan.steps[-1].expect.fields["rows"]
            if i == 5:
                self.assertEqual(len(rows), 2)
                self.assertFalse(call.expect.fields["success"])
                with self.assertRaises(Violation):
                    check(call.expect.fields["reply"], {"errorLabels": []}, {})
            else:
                self.assertEqual(call.expect.fields["reply"].fields["upsertedId"], 3)
                self.assertEqual(rows[-1], {"_id": 3, "x": 34})

    def test_exclusions_and_assertion_drift(self):
        for name in (*model.MULTI, model.SILENT, model.OUTPUT):
            call = self.plans[name, 0].steps[-2]
            event, = call.expect.fields["events"]
            self.assertIn("txnNumber", event["command"].absent)
            self.assertEqual("lsid" in event["command"].absent, name == model.SILENT)
            bad = {"commandName": call.command, "command": {"txnNumber": {"$$exists": True}}}
            with self.assertRaises(Violation):
                published.audit_events(call, [{"client": "client0", "events": [{"commandStartedEvent": bad}]}])
        with self.assertRaises(Unsupported):
            model.schedule({"configureFailPoint": "onPrimaryTransactionalWrite", "mode": {"times": 3}})

    def test_setup_is_never_the_retry_target(self):
        for i, actions in enumerate((["lose"], ["close"], ["close", "close"])):
            index, script = driver.attempt_position(self.plans["insertOne", i])
            self.assertEqual(index, 1)
            self.assertIsNone(script.next_action("insert"))
            self.assertIsNone(script.next_action("hello"))
            self.assertEqual([script.next_action("insert") for _ in actions], actions)
            self.assertIsNone(script.next_action("insert"))
            self.assertEqual(script.applied, actions)
        with self.assertRaises(ValueError):
            loss.Attempts([], ["delete"], ["close", "lose"])

    def test_schedule_is_locked_before_using_a_socket(self):
        plan = deepcopy(next(p for p in contract.published_retry_cases() if "writeFaults" in p.steps[-2].request))
        plan.steps[-2].request["writeFaults"] = ["send"]
        with self.assertRaisesRegex(ValueError, "invalid retryable write program"):
            contract.validate([plan], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "invalid retryable write schedule"):
            driver.observe(None, 1, plan)
        with self.assertRaisesRegex(ValueError, "invalid retryable write program"):
            contract.validate([replace(plan, retry_writes=False)], contract.rulebook(), "client")
