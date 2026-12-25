from dataclasses import replace
import unittest

import contract
from mongo80 import generated_ids as g
from mongo80.terms import ObjectId, Violation, check


class GeneratedId(unittest.TestCase):
    def test_check_position_then_binding_then_readback(self):
        oid = ObjectId(bytes(range(12)))
        for plan in g.histories():
            step, = [call for call in plan.steps if g.WRITE in call.rules]
            fields = step.expect.fields
            command = fields["events"][0]["command"].fields
            row = command["ops"][0]["document"] if "ops" in command else command["documents"][0]
            env = {}
            with self.assertRaisesRegex(Violation, "key order"):
                check(row, {**g.DOC, "_id": oid}, env)
            with self.assertRaises(Violation):
                check(row, {"_id": "string", **g.DOC}, env)
            self.assertEqual(env, {})
            check(row, {"_id": oid, **g.DOC}, env)
            self.assertEqual(env["generatedId"], oid)
            if step.command == "bulkWrite":
                check(fields["result"]["insertResults"]["0"]["insertedId"], oid, env)
                self.assertNotIn("_id", step.request["models"][0]["insertOne"]["document"])
            elif step.request["api"] == "mongoc_collection_insert_one":
                check(fields["reply"].fields["insertedId"], oid, env)
                self.assertNotIn("_id", step.request["document"])
            else:
                appended, = [s for s in plan.steps if "client.collection_append" in s.rules]
                self.assertNotIn("_id", appended.request["document"])
            stored = plan.steps[-1].expect.fields["rows"]
            check(stored, [{"_id": oid, **g.DOC}], env)
            with self.assertRaises(Violation):
                check(stored, [{"_id": ObjectId(bytes(12)), **g.DOC}], env)

    def test_require_read_after_each_api(self):
        rules = contract.rulebook()
        for plan in g.histories():
            with self.assertRaisesRegex(ValueError, "invalid generated identifier"):
                contract.validate([replace(plan, steps=plan.steps[:-1])], rules, "client")
