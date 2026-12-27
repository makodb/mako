from dataclasses import replace
import unittest

from mongo80 import api_stable_txn as m
from mongo80.terms import Binary, Long, Ref, Timestamp, Violation, check
import contract
import run
import stable_fields


class StableRecovery(unittest.TestCase):
    def test_generic_statement_identifier_reaches_only_the_selected_read(self):
        for level in m.LEVELS:
            for commit in (True, False):
                names = set()
                for enabled in (False, True):
                    h = m.client(commit, level=level, numbered=enabled)
                    names.add(h.name)
                    read, = [s for s in h.steps if "client.stable_statement" in s.rules]
                    self.assertEqual(read.request["opts"], {"stmtId": 1} if enabled else {})
                    mode, command = stable_fields.admitted(read)
                    self.assertEqual(mode, "routed")
                    self.assertEqual(command.get("stmtId"), 1 if enabled else None)
                    cmd = read.expect.fields["events"][0]["command"]
                    test = replace(cmd, fields={k: v for k, v in cmd.fields.items() if k == "stmtId"})
                    check(test, read.request["opts"], {})
                    for bad in ({"stmtId": Long(1)}, {"stmtId": True}, {} if enabled else {"stmtId": 1}):
                        with self.assertRaises(Violation):
                            check(test, bad, {})
                    self.assertTrue(all("stmtId" not in s.request.get("opts", {})
                                        for s in h.steps if s is not read))
                    self.assertEqual(h.steps[-1].expect.fields["rows"], [{"_id": 1}] if commit else [])
                self.assertEqual(len(names), 2)

    def test_child_and_parent_recovery_identities(self):
        for h in m.histories(driver=False):
            start, create, body, finish, read, end = h.steps
            self.assertNotIn("apiVersion", start.request)
            for step in h.steps[1:]:
                self.assertEqual(step.request["apiVersion"], "1")
                self.assertIs(step.request["apiStrict"], True)
            self.assertEqual(body.request["lsid"], finish.request["lsid"])
            self.assertEqual(body.request["txnNumber"], Long(0))
            self.assertTrue(body.request["startTransaction"])
            self.assertNotIn("startTransaction", finish.request)
            self.assertEqual(finish.request["recoveryToken"], body.expect.fields["recoveryToken"])
            if "pair" in h.name:
                self.assertEqual(body.request["lsid"]["txnNumber"], Long(35))
            rows = read.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(bool(rows), finish.command == "commitTransaction")
            self.assertTrue(run.independent_tail(h, 4))
            self.assertFalse(run.independent_tail(h, 3))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 4))

    def test_routed_c_credit_needs_explicit_api_and_succeeded_event(self):
        for h in m.histories(driver=True):
            self.assertIn(h, contract.permitted_transactions("client", False))
            start, read, end = [s for s in h.steps if s.request.get("observeRouter")]
            for s in (start, read, end):
                mode, cmd = stable_fields.admitted(s)
                self.assertEqual(mode, "routed")
                self.assertIs(cmd["apiStrict"], True)
                self.assertEqual(cmd["apiVersion"], "1")
                fields = s.expect.fields
                begin, done = fields["routerEvents"]
                for change in ({"phase": "failed"}, {"requestId": Ref("wrong")}, {"server": Ref("other")}):
                    phases = [begin, replace(done, fields={**done.fields, **change})]
                    reply = replace(s.expect, fields={**fields, "routerEvents": phases})
                    self.assertIsNone(stable_fields.admitted(replace(s, expect=reply)))
            token = read.expect.fields["routerEvents"][-1].fields["recoveryToken"]
            body = end.expect.fields["events"][0]["command"]
            if m.DETAILS in end.rules:
                self.assertEqual(body.fields["recoveryToken"], token)
                self.assertTrue(stable_fields.present(body, "recoveryToken.recoveryShardId"))
            else:
                self.assertEqual(body.fields["recoveryToken"].name, token.name)
                self.assertFalse(stable_fields.present(body, "recoveryToken.recoveryShardId"))
            self.assertFalse(run.independent_tail(h, 4))

    def test_explicit_first_level_typed_token_and_monotonic_time(self):
        for level in m.LEVELS:
            for commit in (True, False):
                h = m.client(commit, level=level)
                begin, = [s for s in h.steps if s.request.get("api") == "mongoc_client_session_start_transaction"]
                self.assertEqual(begin.request["level"], level)
                start, read, end = [s for s in h.steps if m.DETAILS in s.rules]
                env = {}
                for i, s in enumerate((start, read, end)):
                    event, = s.expect.fields["events"]
                    cmd = event["command"]
                    body = cmd.fields
                    self.assertEqual(body["$db"], event["database"])
                    stamp = body["$clusterTime"]
                    doc = {"clusterTime": Timestamp((10 << 32) + i),
                           "signature": {"hash": Binary(b"a" * 20), "keyId": Long(0)}}
                    if i:
                        with self.assertRaises(Violation):
                            check(stamp, {**doc, "clusterTime": Timestamp((10 << 32) + i - 2)}, dict(env))
                    check(stamp, doc, env)
                    if s is start:
                        self.assertEqual(body["readConcern"], {"level": level})
                    else:
                        self.assertIn("readConcern", cmd.absent)
                    token = (body if s is end else s.expect.fields["routerEvents"][1].fields)["recoveryToken"]
                    self.assertEqual(token, {"recoveryShardId": "config"})
                    with self.assertRaises(Violation):
                        check(token, {"recoveryShardId": "other"}, {})
