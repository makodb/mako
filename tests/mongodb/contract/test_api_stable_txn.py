from dataclasses import replace
import unittest

from mongo80 import api_stable_txn as m
from mongo80.terms import Long, Ref
import contract
import run
import stable_fields


class StableRecovery(unittest.TestCase):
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
            self.assertEqual(body.fields["recoveryToken"].name, token.name)
            self.assertFalse(stable_fields.present(body, "recoveryToken.recoveryShardId"))
            self.assertFalse(run.independent_tail(h, 4))
