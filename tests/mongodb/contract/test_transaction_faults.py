from dataclasses import replace
import socket
import unittest
from uuid import uuid4

import bsoncodec
import contract
import driver
import loss
import wire
from mongo80 import server_retries, transaction_faults as model
from mongo80.terms import Binary, Violation, check


class InterruptedTransaction(unittest.TestCase):
    def test_connection_closes_only_before_the_first_matching_request(self):
        request = wire.frame(7, {"find": "items", "$db": "contract"})
        with socket.socket() as listener:
            listener.settimeout(3)
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            with loss.discard_first(listener.getsockname()[1], "find", before=True) as relay:
                with wire.connect(relay.server_address[1]) as client, listener.accept()[0] as upstream:
                    upstream.settimeout(3)
                    client.sendall(request)
                    self.assertEqual(client.recv(1), b"")
                    self.assertEqual(upstream.recv(1), b"")
                with wire.connect(relay.server_address[1]) as client, listener.accept()[0] as upstream:
                    upstream.settimeout(3)
                    client.sendall(request)
                    self.assertEqual(loss.frame(upstream), request)
                    reply = wire.frame(8, {"ok": 1})
                    upstream.sendall(reply)
                    self.assertEqual(loss.frame(client), reply)
            self.assertEqual(relay.closed_request, "find")
            self.assertIsNone(relay.discarded)

    def test_dirty_session_cannot_return_to_the_pool(self):
        for plan in model.histories():
            dirty = [s.expect.fields["value"] for s in plan.steps if s.request["api"].endswith("_get_dirty")]
            self.assertEqual(dirty, [False, True, True])
            session = plan.steps[-1].expect.fields["events"][0]["command"].fields["lsid"]["id"]
            prior = Binary(uuid4().bytes, 4)
            with self.assertRaises(Violation):
                check(session, prior, {"previous": prior})
            check(session, Binary(uuid4().bytes, 4), {"previous": prior})

    def test_error_labels_and_no_statement_retry(self):
        for plan in model.histories():
            step, = (s for s in plan.steps if model.CLOSE in s.rules)
            fields = step.expect.fields
            self.assertEqual(len(fields["events"]), 1)
            self.assertEqual(step.request["closeRequest"], fields["closedRequest"])
            labels = fields["reply" if step.command == "insert" else "errorReply"].fields["errorLabels"]
            check(labels, [model.TRANSIENT], {})
            with self.assertRaises(Violation):
                check(labels, [], {})
            if step.command == "insert":
                with self.assertRaises(Violation):
                    check(labels, [model.TRANSIENT, "RetryableWriteError"], {})

    def test_label_lookup_is_exact_repeatable_and_event_free(self):
        for plan in model.histories():
            first, = (i for i, step in enumerate(plan.steps) if model.CLOSE in step.rules)
            labels = [model.TRANSIENT, "TransientTransaction", model.TRANSIENT.lower()]
            if plan.steps[first].command == "insert":
                labels += ["RetryableWriteError", "UnknownTransactionCommitResult"]
            labels.append(model.TRANSIENT)
            calls = [step for step in plan.steps if step.request["api"] == model.HAS_LABEL]
            self.assertEqual(calls, list(plan.steps[first + 1:first + 1 + len(labels)]))
            self.assertEqual([s.request for s in calls], [{"api": model.HAS_LABEL, "label": s} for s in labels])
            for step, label in zip(calls, labels):
                value = label == model.TRANSIENT
                check(step.expect, {"value": value, "events": []}, {})
                for invalid in ({"value": not value}, {"events": [{}]}, {"reply": {}}):
                    with self.assertRaises(Violation):
                        check(step.expect, {"value": value, "events": [], **invalid}, {})

    def test_both_fault_sources_retain_only_the_interrupted_operation(self):
        for command, relay in zip(model.CASES, model.histories()):
            native = server_retries.transaction(command)
            for plan in (relay, native):
                calls = list(map(bsoncodec.decode, driver.inputs(plan)))
                first = next(i for i, call in enumerate(calls) if call["api"] == model.HAS_LABEL)
                saved = [(i, c["retainTransactionError"]) for i, c in enumerate(calls) if "retainTransactionError" in c]
                self.assertEqual(saved, [(first - 1, command)])
                self.assertEqual("closeRequest" in calls[first - 1], plan is relay)
                self.assertFalse(any("retainTransactionError" in s.request for s in plan.steps))
                with self.assertRaisesRegex(ValueError, "unexpected transaction error-label"):
                    list(driver.inputs(replace(plan, retry_reads=1)))

    def test_label_lookup_rejects_transplanted_or_supplied_replies(self):
        for plan in (*model.histories(), *(server_retries.transaction(cmd) for cmd in model.CASES)):
            i = next(i for i, step in enumerate(plan.steps) if step.request["api"] == model.HAS_LABEL)
            step = plan.steps[i]
            injected = replace(step, request={**step.request, "reply": {"errorLabels": [model.TRANSIENT]}})
            marker = replace(step, request={**step.request, "retainTransactionError": "find"})
            with self.assertRaisesRegex(ValueError, "adapter-only"):
                list(driver.inputs(replace(plan, steps=(marker, *plan.steps))))
            for steps in ((step,) + plan.steps, plan.steps[:i] + (injected,) + plan.steps[i + 1:]):
                altered = replace(plan, steps=steps)
                with self.assertRaises(ValueError):
                    contract.validate([altered], contract.rulebook(), "client")
                with self.assertRaisesRegex(ValueError, "unexpected transaction error-label"):
                    list(driver.inputs(altered))

    def test_fault_requires_exact_schedule_and_profile(self):
        for entry in model.histories():
            for plan in (replace(entry, profile="standalone"), replace(entry, retry_reads=False),
                         replace(entry, steps=entry.steps[:-1]), replace(entry, retry_writes=False)):
                with self.assertRaisesRegex(ValueError, "invalid transaction connection loss"):
                    contract.validate([plan], contract.rulebook(), "client")
                with self.assertRaisesRegex(ValueError, "invalid transaction connection loss"):
                    driver.observe(None, 1, plan)
