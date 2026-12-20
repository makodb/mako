import unittest

import contract
import bsoncodec
import wire
from mongo80.bulk import Bulk
from mongo80.bulk_client import execute
from mongo80.terms import Long, Unsupported, Violation, check


class BulkTests(unittest.TestCase):
    def test_error_result_is_absent_when_nothing_succeeded(self):
        item = {"insertOne": {"namespace": "test.a", "document": {"_id": 1}}}
        state = {"test.a": {1: {"_id": 1}}}
        step, after = execute(state, {"models": [item, item], "ordered": False})
        self.assertEqual(after, state)
        self.assertIn("result", step.expect.absent)
        self.assertEqual(set(step.expect.fields["exception"]["writeErrors"]), {"0", "1"})
        with self.assertRaisesRegex(Violation, "result must be absent"):
            check(step.expect, {"result": {}}, {})

    def test_partial_result_uses_original_indexes(self):
        args = {"ordered": False, "verboseResults": True, "models": [
            {"insertOne": {"namespace": "test.a", "document": {"_id": i}}} for i in (1, 2)]}
        step, after = execute({"test.a": {1: {"_id": 1}}}, args)
        expect = step.expect.fields
        self.assertFalse(expect["success"])
        self.assertEqual(expect["result"]["insertResults"], {"1": {"insertedId": 2}})
        self.assertEqual(set(expect["exception"]["writeErrors"]), {"0"})
        self.assertEqual(set(after["test.a"]), {1, 2})

    def test_c_defaults_and_detail_suppression(self):
        args = {"models": [{"insertOne": {"namespace": ns, "document": {"_id": i}}}
                           for i, ns in enumerate(("db.a", "db.b", "db.a"))]}
        step, _ = execute({}, args)
        [event] = step.expect.fields["events"]
        cmd = event["command"].fields
        self.assertIs(cmd["errorsOnly"], True)
        self.assertIs(cmd["ordered"], True)
        self.assertEqual([op["insert"] for op in cmd["ops"]], [0, 1, 0])
        result = step.expect.fields["result"]
        with self.assertRaises(Violation):
            check(result, {**result, "insertResults": {}}, {})

    def test_index_is_original_even_when_success_is_filtered(self):
        plans = {h.name: h.steps for h in contract.compile_plans("bulk")}
        for ordered in (0, 1):
            steps = plans[f"bulk_failure_{ordered}_1"]
            items = steps[1].expect.fields["cursor"].fields["firstBatch"]
            error = {"ok": 0, "idx": 1, "n": 0, "code": 11000,
                     "keyPattern": {"_id": 1}, "keyValue": {"_id": 1}, "errmsg": "duplicate"}
            errors = [error] if ordered else [{**error, "idx": 2}, error]
            check(items, errors, {})
            for bad in (errors[1:], errors + [error], [{**error, "idx": 0}] + errors[1:]):
                with self.assertRaises(Violation):
                    check(items, bad, {})
            beta = steps[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(beta, [{"_id": 1}] if ordered else [{"_id": 1}, {"_id": 3}])

    def test_no_partial_state_for_unmodeled_inputs(self):
        m = Bulk("b")
        insert = {"insert": 0, "document": {"_id": 1}}
        for ops in ([insert], [insert, {"insert": 2}], [insert, insert, {"insert": 1}]):
            with self.assertRaises(Unsupported):
                m.issue(ops, ordered=False)
            self.assertFalse(m.steps)
            self.assertFalse(m.states)

    def test_upsert_is_one_item_effect_and_zero_aggregate_matches(self):
        m = Bulk("b", ("a",))
        m.issue([{"update": 0, "filter": {"_id": 5}, "updateMods": {"$inc": {"x": 2}},
                  "upsert": True}])
        summary = m.steps[0].expect.fields
        self.assertEqual((summary["nMatched"], summary["nModified"], summary["nUpserted"]), (0, 0, 1))
        member = summary["cursor"].fields["firstBatch"].members[0]
        item = {"ok": 1, "idx": 0, "nModified": 0, "upserted": {"_id": 5}}
        check(member, {**item, "n": 1}, {})
        for n in (0, True, -1, 2, Long(1), 1.0):
            with self.assertRaises(Violation):
                check(member, {**item, "n": n}, {})

    def test_sequences_are_disjoint_from_body(self):
        step = contract.compile_plans("bulk")[0].steps[0]
        reader = bsoncodec.Reader(wire.frame(42, step.request, step.sequence)[21:])
        self.assertEqual(reader.document(), {"bulkWrite": 1, "cursor": {"batchSize": 2}, "$db": "admin"})
        for name in ("ops", "nsInfo"):
            self.assertEqual(reader.take(1), b"\1")
            start = reader.pos
            end = start + reader.number("i")
            self.assertEqual(reader.take(len(name) + 1), name.encode() + b"\0")
            docs = [reader.document() for _ in step.request[name]]
            self.assertEqual(docs, step.request[name])
            self.assertEqual(reader.pos, end)
        self.assertEqual(reader.pos, reader.end)
