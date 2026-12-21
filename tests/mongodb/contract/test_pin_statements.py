from copy import deepcopy
import unittest

import contract
import published_pin_statements as published
import sources
from mongo80 import collection_bulk, pin_bulk, pin_faults, pin_statements as model, pinning, routed_txn
from mongo80.terms import Long, Unsupported, Violation, check


class PinnedStatements(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {r["testIndex"]: r for r in sources.rows("pin_statements")}
        cls.plans = {i: model.compile_program(row) for i, row in cls.rows.items()}

    def test_only_the_first_insert_can_commit(self):
        self.assertEqual(set(self.rows), set(range(59)))
        for i, (plan, offsets) in self.plans.items():
            expected = [{"_id": 1}, {"_id": 2}] + ([{"_id": 3}] if i == 0 else [])
            self.assertEqual(plan.steps[-1].expect.fields["rows"], expected)
            failed = plan.steps[offsets[2]]
            self.assertEqual(failed.expect.fields["routerApplied"], [failed.request["routerFault"]])
            event, = failed.expect.fields["events"]
            command = event["command"]
            self.assertIs(command.fields["autocommit"], False)
            self.assertEqual(command.fields["txnNumber"], Long(1))
            self.assertIn("startTransaction", command.absent)
            self.assertIn("recoveryToken", command.absent)
            self.assertEqual(failed.expect.fields["routerEvents"][1].fields["phase"], "failed")
            finish = plan.steps[offsets[-1]]
            sent = finish.expect.fields["events"][0]["command"]
            self.assertEqual(sent.fields["recoveryToken"], pinning.TOKEN)
            self.assertEqual(self.rows[i]["steps"][3], {"name": pinning.SAMPLE, "arguments": {}})

    def test_collection_bulk_uses_the_existing_session_and_returns_zero(self):
        for index in (12, 13, 14, *range(41, 47)):
            plan, offsets = self.plans[index]
            position = offsets[2]
            create, queue, execute, end = plan.steps[position - 2:position + 2]
            self.assertEqual(create.request["api"], collection_bulk.CREATE)
            self.assertTrue(create.request["useSession"])
            self.assertNotIn("writeConcern", create.request["opts"])
            self.assertTrue(queue.expect.fields["queued"])
            self.assertEqual(end.request["api"], collection_bulk.PREFIX + "destroy")
            self.assertIn(pin_bulk.GROUP, execute.rules)
            self.assertNotIn("success", execute.expect.fields)
            self.assertEqual(execute.expect.fields["server"], Long(0))
            false_success = deepcopy(execute)
            false_success.expect.fields["server"] = Long(1)
            with self.assertRaises(ValueError):
                published.failure(false_success, {"errorLabelsContain": [pin_faults.TRANSIENT]})

    def test_client_bulk_requires_an_exception_and_no_partial_result(self):
        for index in (20, 57, 58):
            plan, offsets = self.plans[index]
            step = plan.steps[offsets[2]]
            self.assertIn(pin_bulk.CLIENT, step.rules)
            self.assertIs(step.request["useSession"], True)
            self.assertIn("result", step.expect.absent)
            self.assertEqual(step.request["models"][0]["insertOne"]["namespace"],
                             "contract." + plan.steps[-1].request["collection"])
            mutated = deepcopy(step)
            mutated.expect.fields["exception"].fields["topLevelError"] = False
            with self.assertRaisesRegex(ValueError, "top-level error"):
                published.failure(mutated, {"errorLabelsOmit": [pin_faults.TRANSIENT]})

    def test_interrupt_stays_pinned_but_network_loss_and_transient_release(self):
        for index in (0, 1, 2, 21, 22):
            plan, offsets = self.plans[index]
            failed, owner, finish = [plan.steps[i] for i in offsets[2:]]
            self.assertEqual(owner.expect.fields["value"], routed_txn.SERVER if index in (0, 2) else Long(0))
            if index in (0, 2):
                self.assertIn(routed_txn.PIN, finish.rules)
                with self.assertRaises(Violation):
                    check(failed.expect.fields["reply"], {"errorLabels": [pin_faults.TRANSIENT]}, {})
            else:
                self.assertIn(model.RESELECT, finish.rules)
                with self.assertRaises(Violation):
                    check(failed.expect.fields["reply"], {}, {})
                with self.assertRaises(ValueError):
                    published.failure(failed, {"errorLabelsOmit": [pin_faults.TRANSIENT]})
                started, completed = finish.expect.fields["routerEvents"]
                record = {"requestId": Long(33), "commandName": "abortTransaction", "server": Long(3)}
                env = {}
                check(started, {**record, "phase": "started"}, env)
                check(completed, {**record, "phase": "failed", "failure": {"ok": 0}}, env)
                with self.assertRaises(Violation):
                    check(completed, {**record, "phase": "succeeded", "server": Long(2)}, env)

    def test_do_not_retarget_or_relabel_the_interruption(self):
        row = deepcopy(self.rows[0])
        for fault in ({"failCommands": ["find"], "errorCode": 11601},
                      {"failCommands": ["insert"], "errorCode": 24},
                      {"failCommands": ["insert"], "errorCode": 91, "errorLabels": []}):
            with self.assertRaises(Unsupported):
                model.compile_program({**row, "fault": fault})
        plan, offsets = self.plans[0]
        with self.assertRaisesRegex(ValueError, "error name"):
            published.failure(plan.steps[offsets[2]], {"errorCodeName": "Unexpected"})

    def test_collection_cursor_and_count_errors_have_distinct_public_results(self):
        for index in (15, 16, 17, 18, 19, *range(47, 57)):
            plan, offsets = self.plans[index]
            step = plan.steps[offsets[2]]
            self.assertIn(model.READ, step.rules)
            value = step.expect.fields
            if step.command in ("find", "aggregate") and "count" not in value:
                self.assertIn("errorReply", value)
                self.assertEqual(value["rows"], [])
            else:
                self.assertIn("reply", value)
            if step.command == "insert":
                self.assertEqual(step.request["api"], "mongoc_database_command_with_opts")
                self.assertNotIn("ordered", step.request["command"])
            if "count" in value:
                self.assertEqual(value["count"], Long(-1))
                self.assertEqual(step.command, "aggregate")
                self.assertEqual(step.request["api"], "mongoc_collection_count_documents")
