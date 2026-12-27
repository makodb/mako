from dataclasses import replace
from threading import Event, Lock
from types import SimpleNamespace
from unittest.mock import patch
import unittest

import contract
import driver
import monitor_relay
import obligations
import sources
import wire
from mongo80 import monitor_recovery as model
from mongo80.terms import Binary, Long, Violation, check
from test_client_compression import legacy


class MonitorRecovery(unittest.TestCase):
    def test_only_the_named_application_can_trigger_a_fault(self):
        plan = model.history(model.NETWORK, 0)
        doc = {"isMaster": 1, "client": {"application": {"name": plan.application}}}
        monitor_relay.identify(legacy(doc), plan.application)
        controller = legacy({"isMaster": 1, "client": {"driver": {"name": "controller"}}})
        self.assertFalse(monitor_relay.identify(controller, plan.application, allow_control=True))
        with self.assertRaises(Violation):
            monitor_relay.identify(controller, plan.application)
        with self.assertRaisesRegex(ValueError, "passive"):
            with monitor_relay.observe(1234, plan, passive=True):
                self.fail("unexpected passive observer")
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
        (row, entry), = rows
        primary = {k: v for k, v in row.items() if k != "poolObserver"}
        site, = [s for s in entry["sites"] if s.get("basis") == "poolEvents"]
        self.assertEqual(site["status"], "modeled")
        self.assertEqual(obligations.disposition(primary, site), ("partial", "socketIdentity"))

    def test_application_failure_touches_only_selected_command(self):
        for suite in model.APPLICATION:
            plan = model.application(suite)
            relay = SimpleNamespace(plan=plan, issued=0, lock=Lock())
            for name in ("", "hello", "insert" if plan.intercept == "find" else "find"):
                self.assertIsNone(monitor_relay.reserve(relay, streaming=False, command=name))
            self.assertEqual(monitor_relay.reserve(relay, streaming=False, command=plan.intercept), 1)
            self.assertIsNone(monitor_relay.reserve(relay, streaming=False, command=plan.intercept))
            self.assertIn("retryWrites=false", driver.connection_string(1234, plan, None))
            with self.assertRaises(ValueError):
                driver.connection_string(1234, replace(plan, socket_ms=1), None)
            failure = plan.steps[5].expect.fields
            if plan.intercept == "find":
                self.assertEqual(failure["rows"], [])
            with self.assertRaises(Violation):
                check(failure["error"], {"message": "server failure", "streamSocket": False}, {})

    def test_dropped_insert_preserves_only_acknowledged_batches(self):
        plan = model.application("insert-network-error")
        rows = [*plan.steps[0].request["documents"], *plan.steps[-4].request["documents"]]
        check(plan.steps[-1].expect.fields["rows"], rows, {})
        with self.assertRaises(Violation):
            check(plan.steps[-1].expect.fields["rows"], rows + plan.steps[5].request["documents"], {})
        fields = plan.steps[-3].expect.fields
        with self.assertRaises(Violation):
            check(fields["operations"], [{"command": "insert", "socket": 2}] * 2, {})
        with self.assertRaises(Violation):
            check(fields["unknownCount"], 0, {})

    def test_established_timeout_is_not_a_server_failure(self):
        plan = model.application("find-network-timeout-error")
        self.assertIn("socketTimeoutMS=250", driver.connection_string(1234, plan, None))
        fields = plan.steps[-3].expect.fields
        with self.assertRaises(Violation):
            check(fields["unknownCount"], 1, {})
        with self.assertRaises(Violation):
            check(fields["applicationFaults"], [{"elapsedMS": Long(499)}], {})

    def test_missing_cmap_order_has_no_surrogate_verdict(self):
        import obligations
        plan = model.application(model.POOL)
        (row, entry), = ((r, a) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                         if r.get("history") == plan.name)
        primary = {k: v for k, v in row.items() if k != "poolObserver"}
        for site in entry["sites"][-5:]:
            self.assertEqual(obligations.disposition(primary, site), ("open", None))
            self.assertEqual(site["observerHistory"], row["poolObserver"]["history"])
        self.assertEqual([s["status"] for s in entry["sites"]], ["modeled"] * 8)
        self.assertEqual(entry["sites"][0]["serverHistory"], "native-" + plan.name)

    def test_checkout_failure_follows_discovery_and_requires_both_error_labels(self):
        for suite in model.CHECKOUT:
            plan = model.checkout(suite)
            relay = SimpleNamespace(plan=plan, issued=0, lock=Lock(), rtt=Event())
            self.assertIsNone(monitor_relay.reserve(relay, streaming=False, ordinal=1))
            self.assertIsNone(monitor_relay.reserve(relay, streaming=False, ordinal=2))
            with self.assertRaises(Violation):
                monitor_relay.reserve(relay, streaming=False, ordinal=3)
            relay.rtt.set()
            self.assertEqual(monitor_relay.reserve(relay, streaming=False, ordinal=3), 1)
            with self.assertRaises(Violation):
                monitor_relay.reserve(relay, streaming=False, ordinal=4)
            uri = driver.connection_string(1234, plan, None)
            self.assertIn("serverMonitoringMode=poll", uri)
            self.assertIn("heartbeatFrequencyMS=1000000", uri)
            self.assertEqual(plan.steps[-1].expect.fields["rows"], plan.steps[0].request["documents"])
            call = plan.steps[5].expect.fields
            self.assertEqual(call["events"], [])
            labels = call["reply"].fields["errorLabels"]
            check(labels, ["RetryableError", "SystemOverloadedError"], {})
            for single in labels.required:
                with self.assertRaises(Violation):
                    check(labels, [single], {})
            ready = plan.steps[4].expect.fields["descriptions"]
            with self.assertRaises(Violation):
                check(ready, [{"type": "Standalone" if plan.profile == "replica" else "RSPrimary"}], {})

    def test_shutdown_cannot_steal_seed_or_recovery_insert(self):
        plan = model.shutdown("insert-shutdown-error")
        relay = SimpleNamespace(plan=plan, issued=0, acknowledged=False, lock=Lock())
        self.assertIsNone(monitor_relay.reserve(relay, streaming=False, command="insert"))
        relay.acknowledged = True
        self.assertIsNone(monitor_relay.reserve(relay, streaming=True))
        for ordinal in (1, 2, None):
            self.assertEqual(monitor_relay.reserve(relay, streaming=False, command="insert"), ordinal)
        pair = plan.steps[6]
        self.assertEqual(pair.request["document"], {"_id": 2})
        self.assertEqual(pair.request["pairedCall"]["document"], {"_id": 3})
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": 1}, {"_id": 4}])
        with self.assertRaises(ValueError):
            changed = replace(pair, request={**pair.request, "pairedCall": plan.steps[5].request})
            driver.observe(None, 1234, replace(plan, steps=(*plan.steps[:6], changed, *plan.steps[7:])))

    def test_shutdown_requires_two_overlapping_connections_and_one_transition(self):
        for name in model.PAIRS:
            plan = model.shutdown(name)
            command = plan.intercept
            snapshot = plan.steps[-3].expect.fields
            for field, invalid in (("unknownCount", 2), ("unknownCount", 0), ("overlap", False)):
                with self.assertRaises(Violation):
                    check(snapshot[field], invalid, {})
            def trace(sockets):
                return [{"command": op, "socket": s} for op, s in
                        zip(("insert", command, command, "insert"), sockets, strict=True)]
            check(snapshot["operations"], trace((2, 2, 3, 4)), {})
            for invalid in ((2, 2, 2, 4), (2, 2, 3, 3), (2, 2, 3, 2)):
                with self.assertRaises(Violation):
                    check(snapshot["operations"], trace(invalid), {})
            result = plan.steps[6].expect.fields
            for worker in (result, result["pairedResult"].fields):
                with self.assertRaises(Violation):
                    check(worker["error"], {"domain": "server", "code": 90, "message": "other"}, {})

    def test_cancelled_heartbeat_must_be_the_active_socket_before_retry(self):
        for socket, early, passed in ((4, True, True), (5, True, False), (4, False, False)):
            probe = monitor_relay.Cancellation()
            probe.pending(4)
            probe.arm()
            probe.pending(5)
            if early:
                probe.disconnected(socket)
            probe.retry()
            probe.disconnected(4)
            self.assertEqual(probe.before_retry, passed)
        probe = monitor_relay.Cancellation()
        probe.pending(4)
        probe.disconnected(4)
        with self.assertRaises(Violation):
            probe.arm()

    def test_cancel_retry_preserves_the_logical_statement(self):
        plan = model.cancel()
        self.assertIn("retryWrites=true", driver.connection_string(1234, plan, None))
        previous, = plan.steps[5].expect.fields["events"]
        first, retry = [event["command"] for event in plan.steps[6].expect.fields["events"]]
        uuid = Binary(bytes.fromhex("11223344556647778899aabbccddeeff"), 4)
        bindings = {}
        def actual(command, n):
            return {**command.fields, "lsid": {"id": uuid}, "txnNumber": Long(n)}
        seed = previous["command"]
        check(seed, actual(seed, 1), bindings)
        check(first, actual(first, 2), bindings)
        check(retry, actual(first, 2), bindings)
        for changed in ({"txnNumber": Long(3)}, {"txnNumber": 2},
                        {"documents": [{"_id": 3}]}, {"lsid": {"id": Binary(b"x" * 16, 4)}}):
            with self.assertRaises(Violation):
                check(retry, {**actual(first, 2), **changed}, bindings)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": i} for i in range(1, 4)])

    def test_waiters_are_individually_accounted_for(self):
        plan = model.queue()
        uri = driver.connection_string(1234, plan, None)
        self.assertIn("maxPoolSize=1", uri)
        holder = plan.steps[6]
        self.assertEqual(holder.request["document"], {"_id": 2})
        self.assertEqual(len(holder.expect.fields["events"]), 2)
        for n, (request, result) in enumerate(zip(holder.request["queuedCalls"],
                                                   holder.expect.fields["queuedResults"], strict=True), 3):
            self.assertEqual(request["document"], {"_id": n})
            self.assertEqual(len(result.fields["events"]), 1)
            self.assertEqual(result.fields["reply"].fields["insertedId"], n)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": i} for i in range(1, 9)])
        altered = replace(holder, request={**holder.request, "queuedCalls": holder.request["queuedCalls"][:-1]})
        with self.assertRaises(ValueError):
            driver.connection_string(1234, replace(plan, steps=(*plan.steps[:6], altered, *plan.steps[7:])), None)

    def test_pool_waiter_fault_and_socket_budget(self):
        fields = model.queue().steps[-3].expect.fields
        for action in ({"elapsedMS": Long(99), "closed": True}, {"elapsedMS": Long(100), "closed": False}):
            with self.assertRaises(Violation):
                check(fields["applicationFaults"], [action], {})
        steps = [{"command": "insert", "socket": s} for s in [1, 1] + [2] * 7]
        check(fields["operations"], steps, {})
        check(fields["operations"], steps, {"writeNumber2": Long(2)})
        for changed in (steps[:-1], [steps[0]] * 9, [*steps[:-1], steps[0]], [*steps, steps[-1]]):
            with self.assertRaises(Violation):
                check(fields["operations"], changed, {})

    def test_retry_socket_and_transaction_number_have_different_namespaces(self):
        ops = model.cancel().steps[-3].expect.fields["operations"]
        trace = [{"command": "insert", "socket": n} for n in (1, 1, 2, 2)]
        check(ops, trace, {"writeNumber2": Long(2)})
        with self.assertRaises(Violation):
            check(ops, [trace[0]] * 4, {"writeNumber2": Long(2)})
