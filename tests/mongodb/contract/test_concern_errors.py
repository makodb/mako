from dataclasses import replace
import unittest

import contract
import driver
import loss
import published_concern_errors as published
import sources
from mongo80 import concern_errors as model
from mongo80.terms import Binary, Long, ObjectId, Violation, check
from test_wire import response
import wire


def write(plan):
    call, = (s for s in plan.steps if model.INJECT in s.rules)
    return call


class WriteConcernErrors(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {row["operation"] + str(row["testIndex"]): plan
                     for row, plan in zip(sources.rows("concern_errors"), contract.concern_error_cases(), strict=True)}

    def test_original_and_augmented_replies_are_distinct(self):
        data = {"ok": 1.0, "n": 1, "fields": [1, Long(1), Binary(b"abc")]}
        raw = response(data)
        altered, before = loss.add_concern(raw, 71, model.ERROR)
        check(data, before, {})
        self.assertEqual(raw[4:21], altered[4:21])
        self.assertEqual(raw[25:-1], altered[25:len(raw)-1])
        check({**data, "writeConcernError": model.ERROR}, wire.reply(altered, 71), {})
        for msg in (response({"ok": 0}), response({"ok": 1, "writeConcernError": {}}),
                    response({"ok": 1, "writeErrors": [{}]}), response(data, flags=1), response(data, response_to=3)):
            with self.assertRaises(Violation):
                loss.add_concern(msg, 71, model.ERROR)

    def test_bulk_error_preserves_a_distinct_partial_result(self):
        client = write(self.plans["clientBulkWrite0"]).expect.fields
        self.assertEqual(client["result"]["insertedCount"], Long(1))
        self.assertIs(client["exception"]["topLevelError"], False)
        self.assertEqual(client["exception"]["writeConcernErrors"]["0"]["code"], 79)
        bulk = write(self.plans["bulkWrite0"]).expect.fields
        self.assertEqual(bulk["server"], Long(0))
        reply = bulk["reply"].fields
        self.assertEqual((reply["nInserted"], reply["writeErrors"], reply["writeConcernErrors"]), (1, [], [model.ERROR]))
        with self.assertRaises(ValueError):
            published.audit(self.plans["clientBulkWrite0"], {"writeConcernErrors": [{"code": 64}]})

    def test_generated_id_links_command_result_and_stored_record(self):
        plan = self.plans["insertOne0"]
        fields = write(plan).expect.fields
        oid = ObjectId(bytes(range(12)))
        doc = {"_id": oid, "x": 33}
        env = {}
        check(fields["events"][0]["command"].fields["documents"], [doc], env)
        check(fields["reply"], {"insertedId": oid, "insertedCount": 1, "writeConcernErrors": [model.ERROR]}, env)
        check(plan.steps[-1].expect.fields["rows"], [doc], env)
        with self.assertRaises(Violation):
            check(plan.steps[-1].expect.fields["rows"], [{**doc, "_id": ObjectId(bytes(12))}], env)
        with self.assertRaises(Violation):
            check(fields["beforeConcern"], {"ok": 1, "n": 0}, env)
        self.assertEqual(published.audit(self.plans["insertMany1"], {"isError": True}), "insertManyFailed")
        with self.assertRaises(ValueError):
            published.audit(plan, {"isError": True})

    def test_writing_aggregate_and_find_modify_require_distinct_forms(self):
        for key in ("aggregate0", "aggregate1"):
            self.assertEqual(write(self.plans[key]).expect.fields["rows"], [])
        atomic = write(self.plans["findOneAndUpdate0"]).expect.fields
        self.assertEqual(atomic["reply"].fields["writeConcernError"], model.ERROR)
        with self.assertRaises(Violation):
            check(atomic["error"], {"writeConcern": False, "code": 79, "message": model.ERROR["errmsg"]}, {})

    def test_unreviewed_injection_fails_before_connecting(self):
        plan = self.plans["bulkWrite0"]
        call = write(plan)
        other = replace(call, request={**call.request, "injectConcern": {"code": 91}})
        changed = replace(plan, steps=tuple(other if s is call else s for s in plan.steps))
        for p in (changed, replace(plan, steps=plan.steps[:-1])):
            with self.assertRaisesRegex(ValueError, "invalid write concern error program"):
                contract.validate([p], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "invalid write concern error schedule"):
                driver.observe(None, 1, p)
