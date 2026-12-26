from dataclasses import replace
import unittest

import contract
from mongo80 import standalone_transactions, transaction_commit_loss as model
from mongo80.terms import Binary, Long, Violation, check


class TransactionCommitLoss(unittest.TestCase):
    def test_standalone_preserves_the_preexisting_row(self):
        plan, = standalone_transactions.histories()
        for i, rule in ((1, "retry.standalone"), (3, "txn.standalone")):
            step = plan.steps[i]
            self.assertIn(rule, step.rules)
            check(step.expect, {"ok": 0, "code": 20, "errmsg": "unsupported"}, {})
            for incorrect in ({"ok": 1, "n": 1}, {"ok": 0, "code": 2, "errmsg": "bad request"}):
                with self.assertRaises(Violation):
                    check(step.expect, incorrect, {})
            rows = plan.steps[i + 1].expect.fields["cursor"].fields["firstBatch"]
            check(rows, [{"_id": 0}], {})
            with self.assertRaises(Violation):
                check(rows, [{"_id": 0}, *step.request["documents"]], {})

    def test_committed_reply_must_be_lost_and_only_commit_retried(self):
        plan = model.history()
        call, = (s for s in plan.steps if model.LOSS in s.rules)
        uuid = Binary(bytes.fromhex("a31483bc11ce4ca3976b151da3715d71"), 4)
        binding = plan.steps[1].expect.fields["lsid"]["id"].name
        body = {"commitTransaction": 1, "txnNumber": Long(1), "lsid": {"id": uuid},
                "autocommit": False, "maxTimeMS": Long(20000)}
        first = {"name": "commitTransaction", "database": "admin",
                 "command": {**body, "writeConcern": {"w": 1}}}
        retry = {**first, "command": {**body, "writeConcern": {"w": "majority", "wtimeout": 10000}}}
        result = {"events": [first, retry], "success": True, "reply": {"ok": 1}}
        observed = {**result, "interruptedReply": {"ok": 1}}
        check(call.expect, observed, {binding: uuid})
        for bad in (result, {**observed, "interruptedReply": {"ok": 0}},
                    {**observed, "events": [first]}, {**observed, "events": [first, first]},
                    {**observed, "events": [first, retry, retry]}):
            with self.assertRaises(Violation):
                check(call.expect, bad, {binding: uuid})
        for change in ({"txnNumber": Long(2)}, {"startTransaction": True}, {"maxTimeMS": Long(1)},
                       {"lsid": {"id": Binary(bytes(16), 4)}}, {"writeConcern": {"w": "majority"}}):
            bad = {**retry, "command": {**retry["command"], **change}}
            with self.assertRaises(Violation):
                check(call.expect, {**observed, "events": [first, bad]}, {binding: uuid})

    def test_second_client_observes_one_increment_and_one_insert(self):
        plan = model.history()
        first, last = [s for s in plan.steps if model.OBSERVER in s.rules and s.command == "find"]
        before = [{"_id": 1, "n": 0}]
        after = [{"_id": 1, "n": 1}, {"_id": 2}]
        check(first.expect.fields["rows"], before, {})
        check(last.expect.fields["rows"], after, {})
        for call, rows in ((first, after), (last, before), (last, after[:1]),
                           (last, [{"_id": 1, "n": 2}, {"_id": 2}])):
            with self.assertRaises(Violation):
                check(call.expect.fields["rows"], rows, {})
        # An ordinary read on the writer cannot stand in for the second client.
        calls = list(plan.steps)
        calls[calls.index(first)] = replace(first, request={k: v for k, v in first.request.items()
                                                          if k != "clientSlot"})
        with self.assertRaisesRegex(ValueError, "invalid commit reply loss"):
            contract.validate([replace(plan, steps=tuple(calls))], contract.rulebook(), "client")
