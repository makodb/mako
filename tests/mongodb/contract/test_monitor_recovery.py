from dataclasses import replace
from threading import Lock
from types import SimpleNamespace
from unittest.mock import patch
import unittest

import contract
import driver
import monitor_relay
import sources
import wire
from mongo80 import monitor_recovery as model
from mongo80.terms import Long, Violation, check
from test_client_compression import legacy


class MonitorRecovery(unittest.TestCase):
    def test_only_the_named_application_can_trigger_a_fault(self):
        plan = model.history(model.NETWORK, 0)
        doc = {"isMaster": 1, "client": {"application": {"name": plan.application}}}
        monitor_relay.identify(legacy(doc), plan.application)
        with self.assertRaises(Violation):
            monitor_relay.identify(legacy(doc), "other")
        with self.assertRaises(Violation):
            monitor_relay.identify(wire.frame(1, {"insert": "x"}), plan.application)
        with patch.object(driver, "invoke") as start:
            for changed in (replace(plan, application="unapproved"), replace(plan, times=0),
                            replace(plan, action=(("errorCode", 91),)), replace(plan, steps=plan.steps[1:])):
                with self.assertRaises(ValueError):
                    driver.observe(None, 1234, changed)
                with self.assertRaises(ValueError):
                    driver.connection_string(1234, changed, None)
            start.assert_not_called()

    def test_greeting_failure_correlates_both_protocols(self):
        old = legacy({"isMaster": 1})
        modern = wire.frame(18, {"hello": 1, "$db": "admin"})
        for frame, number, decode in ((old, 17, wire.query_reply), (modern, 18, wire.reply)):
            reply = monitor_relay.error_reply(frame, 91)
            self.assertEqual(decode(reply, number)["code"], 91)
            with self.assertRaises(Violation):
                decode(reply, number + 1)

    def test_initial_failure_before_insert_and_final_readback(self):
        for key in ((model.NETWORK, 0), (model.COMMAND, 0), (model.TIMEOUT, 0)):
            plan = model.history(*key)
            wait, write, status, _, find = plan.steps[4:]
            self.assertEqual(wait.request["waitFor"], "unknown")
            self.assertEqual(write.request["documents"], find.expect.fields["rows"])
            self.assertEqual(find.request["collection"], plan.steps[0].request["collection"])
            self.assertEqual(len(status.expect.fields["greetingFaults"]), plan.times)
            with self.assertRaises(Violation):
                check(wait.expect.fields["descriptions"], [{"type": "Standalone"}], {})
            with self.assertRaises(Violation):
                check(status.expect.fields["descriptions"], [{"type": "Unknown"}] * 2, {})
            with self.assertRaises(Violation):
                check(find.expect.fields["rows"], [{"_id": 1}], {})
        delayed = plan.steps[-3].expect.fields["greetingFaults"]
        with self.assertRaises(Violation):
            check(delayed, [{"elapsedMS": Long(1000)}, {"elapsedMS": Long(999)}], {})

    def test_stream_faults_start_after_write_and_correlate_to_the_last_reply(self):
        plan = model.later(model.COMMAND, 1)
        relay = SimpleNamespace(plan=plan, issued=0, acknowledged=False, lock=Lock())
        self.assertIsNone(monitor_relay.reserve(relay, streaming=True))
        relay.acknowledged = True
        self.assertIsNone(monitor_relay.reserve(relay, streaming=False))
        self.assertEqual(monitor_relay.reserve(relay, streaming=True), 1)
        self.assertEqual(monitor_relay.reserve(relay, streaming=False), 2)
        self.assertIsNone(monitor_relay.reserve(relay, streaming=True))
        request = wire.frame(18, {"hello": 1, "$db": "admin"})
        reply = monitor_relay.error_reply(request, 91, response_to=99)
        self.assertEqual(wire.reply(reply, 99)["code"], 91)
        with self.assertRaises(Violation):
            wire.reply(reply, 18)

    def test_stream_recovery_requires_replacement_and_zero_timeout_requires_reuse(self):
        for key in model.LATER:
            plan = model.later(*key)
            status = plan.steps[-3].expect.fields
            zero = key[0] == model.UNLIMITED
            check(status["writeConnections"], [4, 4 if zero else 7], {})
            with self.assertRaises(Violation):
                check(status["writeConnections"], [4, 7 if zero else 4], {})
            with self.assertRaises(Violation):
                check(status["greetingFaults"], [], {})
            with self.assertRaises(Violation):
                check(status["unknownCount"], 1 if zero else 0, {})
            if zero:
                with self.assertRaises(Violation):
                    check(plan.steps[5].expect.fields["elapsedMS"], Long(749), {})
                with self.assertRaises(Violation):
                    check(status["greetingFaults"], [{"elapsedMS": Long(549)}], {})

    def test_quiet_stream_requires_full_interval_and_same_write_connection(self):
        plan = model.history(model.TIMEOUT, 2)
        status = plan.steps[-3].expect.fields
        check(status["writeConnections"], [3, 3], {})
        for invalid in ([1, 2], [1], [3, 3, 3]):
            with self.assertRaises(Violation):
                check(status["writeConnections"], invalid, {})
        with self.assertRaises(Violation):
            check(plan.steps[5].expect.fields["elapsedMS"], Long(1999), {})
        rows = [(r, a) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if r.get("history") == plan.name]
        (_, entry), = rows
        self.assertEqual([s["basis"] for s in entry["sites"] if s["status"] == "partial"], ["socketIdentity"])
