from copy import deepcopy
import unittest

import contract
import driver_model
import sources
import wire
from mongo80 import bulk, bulk_failures
from mongo80.terms import Long, ObjectId, Unsupported, Violation, check


class ClientBulkFailures(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name: p for p in contract.compile_plans("bulk-errors")}

    def test_published_inputs_and_reviewed_peers(self):
        self.assertEqual(len(self.plans), 9)
        inputs = sources.rows("bulk_failures")
        self.assertEqual(len(inputs), 7)
        for vector in inputs:
            self.assertEqual(set(vector), {"testIndex", "arguments", "documents"})
            self.assertTrue(all("namespace" not in next(iter(m.values())) for m in vector["arguments"]["models"]))
        names = {r["history"] for r in sources.rows("unified")
                 if r["suite"].startswith("crud/unified/client-bulkWrite-error")}
        self.assertEqual(names, {c.name for c in bulk_failures.CASES} |
                         {p for p in self.plans if p.startswith("driver-")})

    def test_partial_results_are_indexed_in_input_coordinates(self):
        for i, ids in ((0, [2, 3]), (1, [2]), (2, [2, 3]), (4, [1, 2, 3])):
            _, call, read = self.plans[f"driver-bulk_failure_{i}"].steps
            result = call.expect.fields
            errors = result["exception"]["writeErrors"]
            key = "0" if i == 4 else "1"
            self.assertEqual(list(errors), [key])
            self.assertEqual(errors[key]["code"], 17276)
            self.assertEqual([row["_id"] for row in read.expect.fields["rows"]], ids)
            if i == 4:
                self.assertIn("result", call.expect.absent)
            else:
                partial = result["result"]
                self.assertEqual(partial["deletedCount"], Long(3 - len(ids)))
                if i == 2:
                    self.assertNotIn("deleteResults", partial)
                else:
                    self.assertEqual(set(partial["deleteResults"]), {"0", "2"} if i == 1 else {"0"})
                with self.assertRaises(Violation):
                    check(partial, {**partial, "deletedCount": Long(3)}, {})

    def test_undefined_variable_and_independent_deletes(self):
        point = {"delete": 0, "filter": {"_id": 1}, "multi": False}
        other = {"delete": 0, "filter": {"_id": 2}, "multi": False}
        invalid = {"delete": 0, "filter": {"$expr": {"$eq": ["$_id", "$$id2"]}}}
        seed = {0: {1: {"_id": 1}, 2: {"_id": 2}}}
        for ordered in (True, False):
            after, summary, outputs = bulk.transition(seed, 1, [point, invalid, other], ordered, set())
            self.assertEqual(summary["nErrors"], 1)
            self.assertEqual(outputs[1].fields["idx"], 1)
            self.assertEqual(set(after[0]), {2} if ordered else set())
        self.assertFalse(bulk.unbound_delete(invalid, {"let": {"id2": 1}}))
        for overlap in (point, {"delete": 0, "filter": {}}, {"insert": 0, "document": {"_id": 3}}):
            with self.assertRaises(Unsupported):
                bulk.transition(seed, 1, [point, overlap], False, set())

    def test_local_failures_prevent_dispatch(self):
        for i in (6, 7, 8):
            start, op, read = self.plans[f"driver-bulk_failure_{i}"].steps
            self.assertEqual(op.expect.fields["events"], [])
            self.assertTrue(op.expect.fields["exception"].fields["invalidArgument"])
            self.assertIn("result", op.expect.absent)
            self.assertEqual(start.request["documents"], read.expect.fields["rows"])

    def test_peer_needs_both_sequences_and_one_identifier(self):
        case = bulk_failures.Case("command")
        plan, _ = case.compile()
        event, = plan.steps[0].expect.fields["events"]
        cmd = deepcopy(event["command"].fields)
        cmd["$db"] = event["database"]
        key = cmd["ops"][0]["document"]["_id"] = ObjectId(bytes(range(12)))
        for names in (("ops", "nsInfo"), ("nsInfo", "ops")):
            env = {}
            driver_model.verify_bulk(wire.frame(1, cmd, names), event, case.hello(), env)
            self.assertEqual(env, {"generated": key})
        for names in (None, ("ops",), ("nsInfo",)):
            with self.assertRaises(Violation):
                driver_model.verify_bulk(wire.frame(1, cmd, names), event, case.hello(), {})
        cmd["ops"][0]["document"]["_id"] = 1
        with self.assertRaises(Violation):
            driver_model.verify_bulk(wire.frame(1, cmd, ("ops", "nsInfo")), event, case.hello(), {})

    def test_concern_error_keeps_result_and_command_error_keeps_reply(self):
        for case in bulk_failures.CASES:
            plan, (reply,) = case.compile()
            expect = plan.steps[0].expect
            fields = expect.fields
            self.assertFalse(fields["success"])
            exc = fields["exception"]
            if case.mode == "concern":
                self.assertFalse(exc["topLevelError"])
                self.assertEqual(exc["writeConcernErrors"]["0"]["code"], 91)
                self.assertEqual(fields["result"]["insertResults"]["0"], {"insertedId": 10})
            else:
                self.assertIn("result", expect.absent)
                self.assertEqual(exc["errorReply"], reply)
                self.assertEqual(exc["code"], 8)
