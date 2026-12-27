from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import sources
from mongo80 import runner_retries as model
from mongo80.terms import Bind, Kind, Ref, Violation, check


class RunnerRetries(unittest.TestCase):
    def test_each_source_reuses_only_the_reviewed_input_programs(self):
        rows = {(r["suite"].split("/")[-1], r["testIndex"]): r for r in sources.rows("unified")
                if r["suite"].startswith("unified/poc-") and "history" in r}
        for i in range(3):
            row = rows["poc-retryable-writes.json", i]
            self.assertEqual(row["history"], f"driver-published_retry_findoneandupdate_{i}")
            self.assertNotIn("commandEvents", row["checked"])
        for i in range(2):
            row = rows["poc-transactions-mongos-pin-auto.json", i]
            self.assertEqual(row["history"], f"driver-txn_router_mongos_pin_auto_{i}")
            self.assertIn("commandEvents", row["checked"])

    def test_operation_owner_limits_attempts(self):
        for i, plan in enumerate(contract.runner_reads()):
            step = plan.steps[-1]
            results = step.expect.fields
            self.assertEqual(plan.retry_reads, i != 2)
            self.assertEqual(len(results["events"]), 1 if i == 2 else 2)
            self.assertEqual(results["success"], i not in (2, 3))
            self.assertEqual(step.request["readFaults"], ([11600], ["close"], ["close"],
                                                         ["close", "close"], ["close"])[i])
            self.assertEqual(step.request["readFaults"], results["readFaultsApplied"])
            with self.assertRaises(Violation):
                check(results["readFaultsApplied"], [], {})
        self.assertEqual(model.read(0).steps[-1].expect.fields["rows"], model.seed(3)[1:])
        self.assertEqual(model.read(1).steps[-1].expect.fields["rows"], model.seed(2))

    def test_reject_modified_read_faults_before_opening_relay(self):
        plan = contract.runner_reads()[3]
        extra = deepcopy(plan)
        extra.steps[-1].request["readFaults"].append("close")
        for bad in (replace(plan, retry_reads=False), replace(plan, profile="standalone"), extra):
            with self.assertRaisesRegex(ValueError, "runner read"):
                contract.validate([bad], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "runner read"):
                driver.observe(None, 1, bad)

    def test_rejection_and_concern_reuse_the_same_statement(self):
        for i, count in ((3, 4), (5, 3)):
            _, insert, final = model.insert(i).steps
            fields = insert.expect.fields
            first, second = [e["command"].fields for e in fields["events"]]
            self.assertEqual(first["documents"], second["documents"])
            for key in ("lsid", "txnNumber"):
                left, right = first[key], second[key]
                if key == "lsid":
                    left, right = left["id"], right["id"]
                self.assertIsInstance(left, Bind)
                self.assertEqual(right, Ref(left.name, left.kind))
            self.assertEqual(fields["success"], i == 3)
            self.assertEqual(len(fields["lostWriteReplies"]), 0 if i == 3 else 2)
            rows = final.expect.fields["rows"]
            self.assertEqual(rows, model.seed(count))
            with self.assertRaises(Violation):
                check(rows, rows + [rows[-1]], {})

    def test_retry_label_is_required_on_exhaustion_and_forbidden_when_disabled(self):
        disabled = model.insert(4)
        self.assertFalse(disabled.retry_writes)
        _, insert, final = disabled.steps
        only, = insert.expect.fields["events"]
        self.assertIn("txnNumber", only["command"].absent)
        self.assertEqual(only["command"].fields["lsid"]["id"].kind, Kind.UUID4)
        self.assertEqual(final.expect.fields["rows"], model.seed(2))
        reply = insert.expect.fields["reply"]
        check(reply, {}, {})
        with self.assertRaises(Violation):
            check(reply, {"errorLabels": [model.LABEL]}, {})
        failed = model.insert(5).steps[1].expect.fields["reply"]
        fields = {"insertedCount": 1, "writeConcernErrors": [model.ISSUE]}
        check(failed, {**fields, "errorLabels": [model.LABEL]}, {})
        with self.assertRaises(Violation):
            check(failed, fields, {})
