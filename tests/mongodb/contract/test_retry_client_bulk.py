from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import published_retry_bulk as published
import sources
from mongo80 import retry_client_bulk as model
from mongo80.terms import Long, Unsupported, Violation, check


class ClientBulkRetries(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("retry_client_bulk")}
        cls.plans = {key: model.compile_program(r) for key, r in cls.rows.items()}

    def test_mixed_retry_preserves_each_index(self):
        plan = self.plans[model.SERVER, 0]
        call = plan.steps[1]
        first, retry = call.expect.fields["events"]
        for name in ("ops", "nsInfo", "ordered", "errorsOnly"):
            self.assertEqual(first["command"].fields[name], retry["command"].fields[name])
        result = call.expect.fields["result"]
        self.assertEqual(result["insertResults"], {"0": {"insertedId": 4}})
        self.assertEqual(set(result["updateResults"]), {"1", "2"})
        self.assertEqual(result["deleteResults"], {"3": {"deletedCount": Long(1)}})
        self.assertEqual(plan.steps[-1].expect.fields["rows"],
                         [{"_id": 1, "x": 12}, {"_id": 2, "x": 222}, {"_id": 4, "x": 44}])

    def test_lost_request_and_exhaustion(self):
        for i in range(2):
            plan = self.plans[model.NETWORK, i]
            call = plan.steps[1]
            self.assertEqual(len(call.expect.fields["events"]), 2)
            self.assertEqual(call.request["writeFaults"], ["close"] * (i + 1))
            self.assertEqual(len(plan.steps[-1].expect.fields["rows"]), 4 - i)
            if i:
                self.assertIn("result", call.expect.absent)
                error = call.expect.fields["exception"].fields
                self.assertTrue(error["streamSocket"])
                with self.assertRaises(Violation):
                    check(error["errorReply"], {"errorLabels": []}, {})

    def test_multi_or_disabled_prevents_retry_despite_label(self):
        for i in (1, 4):
            plan = self.plans[model.SERVER, i]
            self.assertEqual(plan.retry_writes, i == 1)
            fields = plan.steps[1].expect.fields
            event, = fields["events"]
            self.assertIn("txnNumber", event["command"].absent)
            self.assertFalse(fields["success"])
            self.assertEqual(fields["exception"].fields["code"], 189)
            self.assertEqual(plan.steps[-1].expect.fields["rows"], self.rows[model.SERVER, i]["documents"])

    def test_ack_error_has_result_and_no_top_level_error(self):
        plan = self.plans[model.SERVER, 3]
        result = plan.steps[1].expect.fields
        self.assertFalse(result["success"])
        self.assertFalse(result["exception"]["topLevelError"])
        self.assertEqual(result["result"]["deletedCount"], Long(1))
        self.assertEqual(result["exception"]["writeConcernErrors"]["0"]["code"], 91)
        self.assertEqual(result["lostWriteReplies"][0].fields["cursor"].fields["firstBatch"], [])
        self.assertEqual(len(result["events"]), 1)
        good = self.plans[model.SERVER, 2].steps[1].expect.fields
        self.assertEqual(len(good["events"]), 2)
        self.assertEqual(len(good["lostWriteReplies"][0].fields["cursor"].fields["firstBatch"].members), 4)
        self.assertTrue(good["success"])

    def test_reject_source_drift_and_wrong_client_option(self):
        row = deepcopy(self.rows[model.SERVER, 0])
        row["fault"]["data"]["errorLabels"] = []
        with self.assertRaises(Unsupported):
            model.compile_program(row)
        plan = next(p for p in contract.published_retry_cases() if p.name == self.plans[model.SERVER, 4].name)
        with self.assertRaisesRegex(ValueError, "invalid retryable write program"):
            contract.validate([replace(plan, retry_writes=True)], contract.rulebook(), "client")
        with self.assertRaises(Violation):
            published.audit_events(plan.steps[1], [{"client": "client0", "events": []}], "client0")
