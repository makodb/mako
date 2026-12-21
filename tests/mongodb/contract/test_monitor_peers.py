from dataclasses import replace
import unittest

import contract
import contract_export
import sources
from mongo80 import apm, monitored_concern, private_events
from mongo80.terms import Binary, Kind, Long, Ref, Violation, check


def getter(item, key):
    return item["calls"]["mongoc_apm_command_" + item["phase"] + "_get_" + key]


class MonitorPeerTests(unittest.TestCase):
    def test_source_links_never_install_peer_commands_in_deployments(self):
        rows = [r for r in sources.rows("unified") if r["suite"].startswith("command_monitoring/")]
        eligible = {r["history"] for r in rows if r["gate"] == "candidate"}
        peers = {c.name for c in (*private_events.CASES, *monitored_concern.CASES)}
        self.assertEqual(len(rows), 22)
        self.assertEqual(len(eligible), 16)
        self.assertEqual(len(peers), 10)
        self.assertEqual({p.name for p in contract.compile_plans("monitored-reads")}, eligible - peers)
        self.assertFalse(peers.intersection(p.name for p in contract.compile_plans("all")))
        for c in private_events.CASES:
            plan, _ = c.compile()
            with self.assertRaisesRegex(ValueError, "callback lifetime"):
                contract.validate([plan], contract.rulebook(), "client")

    def test_visible_wire_and_hidden_application_fields(self):
        for case in private_events.CASES:
            plan, exchanges = case.compile()
            calls = [s for s in plan.steps if s.command is not None]
            self.assertNotIn(apm.HOOKS[2], [s.request["api"] for s in plan.steps])
            for step, (wire, reply) in zip(calls, exchanges, strict=True):
                command = step.request["command"]
                self.assertEqual(wire["command"].fields, command)
                event, *done = step.expect.fields["callbacks"]
                body = getter(event, "command")
                self.assertEqual(event["phase"], "started")
                if case.index in (11, 12):
                    check(body, command, {})
                    check(getter(done[0], "reply"), reply, {})
                    with self.assertRaises(Violation):
                        check(body, {}, {})
                else:
                    self.assertEqual(body, {})
                    with self.assertRaises(Violation):
                        check(body, command, {})
                    for event in done:
                        self.assertEqual(getter(event, "reply"), {})
                        with self.assertRaises(Violation):
                            check(getter(event, "reply"), reply, {})
                self.assertEqual(len(done), int(step.expect.fields["success"]))

    def test_retryable_concern_still_emits_success(self):
        case, = monitored_concern.CASES
        plan, exchanges = case.compile()
        self.assertTrue(plan.retry_writes)
        insert, = (s for s in plan.steps if s.command == "insert")
        self.assertEqual(insert.request["api"], "mongoc_collection_insert_one")
        self.assertTrue(insert.expect.fields["success"])
        a, b, c, d = insert.expect.fields["callbacks"]
        self.assertEqual([e["phase"] for e in (a, b, c, d)], ["started", "succeeded"] * 2)
        self.assertEqual(getter(c, "operation_id"), Ref(getter(a, "operation_id").name))
        self.assertEqual(getter(c, "command").fields["lsid"]["id"], Ref("logical", Kind.UUID4))
        self.assertEqual(getter(a, "command").fields["txnNumber"], Long(1))
        for callback, (_, reply) in zip((b, d), exchanges[:2], strict=True):
            check(getter(callback, "reply"), reply, {})
        with self.assertRaises(Violation):
            check(getter(d, "reply"), exchanges[0][1], {})
        with self.assertRaises(Violation):
            check(getter(b, "reply"), exchanges[1][1], {})

    def test_shutdown_retires_the_first_connection_before_retry(self):
        case, = monitored_concern.CASES
        plan, exchanges = case.compile()
        exported = contract_export.publish(plan, contract.rulebook(), case, exchanges)["driverPeer"]
        self.assertEqual(exported["reconnect"], contract_export.term(case.reconnect()))
        self.assertEqual(case.reconnect()["after"], 1)
        self.assertEqual(contract_export.term(case.reconnect()["handshake"]), exported["handshake"])
        first, second = case.hello()["connectionId"], case.reconnect()["limits"]["connectionId"]
        self.assertEqual((first, second), (Long(847), Long(848)))
        insert, = (s for s in plan.steps if s.command == "insert")
        a, b, c, d = insert.expect.fields["callbacks"]
        for event, expected, stale in ((a, first, second), (b, first, second),
                                       (c, second, first), (d, second, first)):
            term = getter(event, "server_connection_id_int64")
            check(term, expected, {})
            with self.assertRaises(Violation):
                check(term, stale, {})
        self.assertNotEqual(getter(a, "request_id").name, getter(c, "request_id").name)

    def test_session_and_transaction_reuse_before_cleanup(self):
        case, = monitored_concern.CASES
        _, exchanges = case.compile()
        first, second, end = [event["command"] for event, _ in exchanges]
        session = Binary(bytes.fromhex("b5223b02eb5a4a1d904de17ce8ef3a20"), 4)
        doc = {**first.fields, "lsid": {"id": session}}
        bindings = {}
        check(first, doc, bindings)
        check(second, doc, bindings)
        check(end, {"endSessions": [{"id": session}]}, bindings)
        with self.assertRaises(Violation):
            check(second, {**doc, "txnNumber": Long(2)}, bindings)
        with self.assertRaises(Violation):
            check(second, {**doc, "lsid": {"id": replace(session, data=bytes(16))}}, bindings)
