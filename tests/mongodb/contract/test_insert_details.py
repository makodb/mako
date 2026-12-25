from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import insert_details as i
from mongo80.terms import Violation, check


class ErrorDetails(unittest.TestCase):
    def test_complete_validation_document_matches_the_success_event(self):
        plan = i.validation()
        _, call, empty, _, read = plan.steps
        doc = call.request["document"]
        data = {"failingDocumentId": doc["_id"], "details": {"operatorName": "$type", "nested": [1, 2]}}
        item = {"code": 121, "index": 0, "errmsg": "invalid", "errInfo": data}
        raw = {"ok": 1.0, "n": 0, "writeErrors": [item]}
        env = {}
        check(call.expect.fields["serverReplies"], [{"name": "insert", "reply": raw}], env)
        observed = {"insertedCount": 0, "writeErrors": [deepcopy(item)]}
        check(call.expect.fields["reply"], observed, env)
        observed["writeErrors"][0]["errInfo"]["details"]["nested"].pop()
        with self.assertRaises(Violation):
            check(call.expect.fields["reply"], observed, env)
        self.assertEqual(empty.expect.fields["rows"], [])
        self.assertEqual(read.expect.fields["rows"], [{"_id": doc["_id"], "x": "accepted"}])
        with self.assertRaisesRegex(ValueError, "invalid insert validation"):
            contract.validate([replace(plan, steps=plan.steps[:2])], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "unregistered insert"):
            driver.connection_string(27017, replace(plan, steps=plan.steps[1:]), None)

    def test_concern_details_are_exact_despite_successful_write(self):
        start, call, stop, read = i.native().steps
        self.assertEqual(start.request["command"]["mode"], {"times": 1})
        self.assertEqual(stop.request["command"]["mode"], "off")
        self.assertEqual(read.expect.fields["rows"], [call.request["document"]])
        item = deepcopy(start.request["command"]["data"]["writeConcernError"])
        check(call.expect.fields["reply"], {"insertedCount": 1, "insertedId": 8, "writeConcernErrors": [item]}, {})
        del item["errInfo"]["writeConcern"]["provenance"]
        with self.assertRaises(Violation):
            check(call.expect.fields["reply"], {"insertedCount": 1, "insertedId": 8, "writeConcernErrors": [item]}, {})
        with self.assertRaises(Violation):
            check(call.expect.fields["serverReplies"],
                  [{"name": "insert", "reply": {"ok": 1, "n": 1, "writeConcernError": item}}], {})
