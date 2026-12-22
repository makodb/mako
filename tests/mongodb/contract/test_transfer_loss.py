from dataclasses import replace
from io import BytesIO
from threading import Lock
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

import contract
import driver
import loss
import run
import wire
from mongo80 import owners, pin_faults, replica, routed_txn, transfer_loss as model
from mongo80.terms import Long, Number, Violation, check
from test_wire import response


class TransferInterruption(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans(model.SUITE)

    def test_all_fault_orders_and_both_shard_orders(self):
        self.assertEqual(len(self.plans), 13)
        self.assertEqual(self.plans[0], owners.bootstrap())
        self.assertEqual(list(run.deployments(self.plans)), [(replica.SHARDS, self.plans)])
        all_dbs = set()
        for p in self.plans[1:]:
            self.assertEqual(run.selected(model.SUITE, p.name), [owners.bootstrap(), p])
            first, repeat = [s for s in p.steps if s.command == "commitTransaction"]
            actions = first.request["transferFaults"]
            self.assertEqual(first.expect.fields["transferApplied"], actions)
            self.assertEqual(len(first.expect.fields["hiddenCommits"]), actions.count("lose"))
            self.assertEqual(p.retry_writes, actions[-1] != "send")
            writes = [s for s in p.steps if s.command == "update"]
            dbs = {s.request["database"] for s in writes}
            self.assertEqual((len(writes), len(dbs)), (2, 2))
            self.assertTrue(all_dbs.isdisjoint(dbs))
            all_dbs.update(dbs)
            initial, retry = first.expect.fields["events"]
            explicit, = repeat.expect.fields["events"]
            updated = first.expect.fields["reply"].fields.get("recoveryToken",
                                                              retry["command"].fields["recoveryToken"])
            fields = {**retry["command"].fields, "recoveryToken": updated}
            self.assertEqual(explicit, {**retry, "command": replace(retry["command"], fields=fields)})
            self.assertEqual(updated.name == "transferToken4", actions[-1] != "send")
            self.assertEqual(initial["command"].fields["writeConcern"], {"w": "majority"})
            self.assertEqual(retry["command"].fields["writeConcern"],
                             {"w": "majority", "wtimeout": Number(10000, True)})
            for field in ("lsid", "txnNumber", "recoveryToken", "autocommit"):
                self.assertEqual(initial["command"].fields[field], retry["command"].fields[field])
            self.assertEqual(initial["command"].fields["recoveryToken"].name, "transferToken4")
            labels = first.expect.fields["commitLabels"]
            self.assertFalse(labels[pin_faults.TRANSIENT])
            self.assertEqual(labels[pin_faults.UNKNOWN], p.retry_writes)

    def test_unknown_commit_and_visibility_before_explicit_retry(self):
        for p in self.plans[1:]:
            first, repeat = [s for s in p.steps if s.command == "commitTransaction"]
            gap = p.steps[p.steps.index(first) + 1:p.steps.index(repeat)]
            owner, = [s for s in gap if s.request["api"] == "mongoc_client_session_get_server_id"]
            dirty, = [s for s in gap if s.request["api"] == "mongoc_client_session_get_dirty"]
            self.assertTrue(dirty.expect.fields["value"])
            actions = first.request["transferFaults"]
            if actions[-1] != "send":
                self.assertFalse(first.expect.fields["success"])
                self.assertEqual(owner.expect.fields["value"], Long(0))
                expected = first.expect.fields["reply"]
                required = [pin_faults.UNKNOWN, "RetryableWriteError"]
                check(expected, {"errorLabels": required}, {})
                for bad in (required[:1], required[1:], required + [pin_faults.TRANSIENT]):
                    with self.assertRaises(Violation):
                        check(expected, {"errorLabels": bad}, {})
            else:
                self.assertEqual(owner.expect.fields["value"], routed_txn.SERVER)
            before = [s for s in gap if model.WINDOW in s.rules]
            self.assertEqual([s.expect.fields["rows"][0]["balance"] for s in before],
                             [10, 10] if actions == ["close", "close"] else [7, 13])
            self.assertEqual([s.expect.fields["rows"][0]["balance"] for s in p.steps[-2:]], [7, 13])

    def test_callbacks_require_a_new_retry_and_the_correct_completion(self):
        for p in self.plans[1:]:
            target, = [s for s in p.steps if model.SOCKET in s.rules]
            expected = target.expect.fields["routerEvents"]
            def event(phase, request):
                row = {"commandName": "commitTransaction", "server": Long(17),
                       "phase": phase, "requestId": Long(request)}
                if phase == "failed":
                    row.update(streamSocket=True, failure={})
                return row
            last = "succeeded" if target.expect.fields["success"] else "failed"
            rows = [event("started", 100), event("failed", 100), event("started", 101), event(last, 101)]
            if last == "succeeded":
                rows[-1]["recoveryToken"] = {}
            env = {routed_txn.SERVER.name: Long(17)}
            check(expected, rows, env.copy())
            for i in range(4):
                wrong = [*rows]
                wrong[i] = {**wrong[i], "requestId": Long(100 if i >= 2 else 101)}
                with self.assertRaises(Violation):
                    check(expected, wrong, env.copy())

    def test_relay_scope_including_explicit_retry(self):
        for script in model.SCRIPTS:
            faults = loss.Attempts([], ["commitTransaction"] * 2, script, commit=True)
            server = SimpleNamespace(lock=Lock(), port=1, command="", discarded=None, errors=[],
                                     before=False, concern=None, skip=0, attempts=faults)
            for name, action in (("update", "send"), ("commitTransaction", script[0]),
                                 ("commitTransaction", script[1]), ("commitTransaction", "send")):
                request = wire.frame(71, {name: 1, "$db": "admin"})
                reply = response({"ok": 1})
                client, upstream = MagicMock(), MagicMock()
                client.recv.side_effect = BytesIO(request).read
                upstream.__enter__.return_value = upstream
                upstream.recv.side_effect = BytesIO(reply).read
                with patch.object(wire, "connect", return_value=upstream):
                    loss.Connection(client, None, server)
                self.assertEqual(upstream.sendall.call_count, int(action != "close"))
                self.assertEqual(client.sendall.call_count, int(action == "send"))
            self.assertFalse(server.errors)
            self.assertEqual(faults.applied, list(script))
            self.assertEqual(faults.replies, [{"ok": 1}] * script.count("lose"))

    def test_schedule_mutations_fail_before_connecting(self):
        p = self.plans[1]
        bad = replace(p, retry_writes=not p.retry_writes)
        with self.assertRaisesRegex(ValueError, "transfer interruption"):
            contract.validate([bad], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "transfer interruption"):
            driver.observe(None, 1, bad)
        for commands, actions in ((["commitTransaction"] * 2, ["close"]),
                                  (["abortTransaction"] * 2, ["close", "lose"]),
                                  (["commitTransaction"] * 2, ["send", "lose"])):
            with self.assertRaises(ValueError):
                loss.Attempts([], commands, actions, commit=True)
