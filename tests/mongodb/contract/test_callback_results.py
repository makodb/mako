from copy import deepcopy
import unittest

import contract
import run
from mongo80 import callback_client as native, driver_helpers as helpers, replica
from mongo80.terms import Binary, Long, Violation, check


class TransactionResults(unittest.TestCase):
    def test_returned_value_or_error_and_database_effect(self):
        cases = [helpers.callback(True), helpers.callback(False)]
        self.assertEqual(contract.compile_plans("callback-results"), cases)
        groups = list(run.deployments(run.selected("callback-results", None)))
        self.assertEqual(groups, [("replica", [replica.bootstrap(), p]) for p in cases])
        for reject, program in zip((True, False), cases, strict=True):
            step, = program.steps
            self.assertIs(step.request["reject"], reject)
            row = {"_id": 1, "n": 2}
            shared = {"autocommit": False, "txnNumber": Long(1), "lsid": {"id": Binary(bytes(16), 4)}}
            command = "abortTransaction" if reject else "commitTransaction"
            events = [{"databaseName": "callback", "command":
                       dict(shared, insert="values", documents=[row], startTransaction=True)},
                      {"databaseName": "admin", "command": {**shared, command: 1}}]
            outcome = {"sameException": True} if reject else {"value": {"custom": "inserted", "key": 1}}
            calls = [{"sameSession": True, "inTransaction": True, "inserted": 1}]
            result = {"result": outcome, "invocations": calls, "events": events,
                      "inTransaction": False, "documents": [] if reject else [row]}
            check(step.expect, result, {})
            changed = deepcopy(events)
            changed[1]["command"]["txnNumber"] = Long(2)
            for key, wrong in (("result", {"sameException": False} if reject else {"value": True}),
                               ("invocations", calls * 2), ("events", changed), ("inTransaction", True),
                               ("documents", [row] if reject else [])):
                with self.assertRaises(Violation):
                    check(step.expect, {**result, key: wrong}, {})

    def test_exact_c_error_survives_the_callback(self):
        for program in [("reject",), ("retry", "reject"), ("uncertain",)]:
            p = native.history(program)
            call, = (s for s in p.steps if s.request["api"] == native.API)
            error = call.expect.fields["error"]
            value = {"application": True, "code": 1, "message": "callback requested failure"}
            check(error, value, {})
            for wrong in (dict(value, code=2), dict(value, message="replaced"), dict(value, application=False)):
                with self.assertRaises(Violation):
                    check(error, wrong, {})
