from dataclasses import replace
import unittest

import contract
from mongo80 import bulk_payload as p, stable_client
from mongo80.terms import Bind, Long, OrderedDocument, Ref, Unsupported


class PayloadLimit(unittest.TestCase):
    def test_commands_share_operation_id_and_ack_policy(self):
        for ack in (False, True):
            plan = p.history(ack)
            hello, create, call, count = plan.steps
            self.assertEqual(hello.command, "hello")
            self.assertEqual(create.command, "create")
            self.assertEqual(len(call.request["models"]), 3)
            a, b = call.expect.fields["events"]
            self.assertIsInstance(a["operationId"], Bind)
            self.assertIsInstance(b["operationId"], Ref)
            self.assertEqual(a["operationId"].name, b["operationId"].name)
            for event, size in ((a, 2), (b, 1)):
                fields = event["command"].fields
                self.assertIs(fields["ordered"], ack)
                self.assertEqual(fields.get("writeConcern"), None if ack else {"w": 0})
                self.assertEqual(len(fields["ops"]), size)
                for op in fields["ops"]:
                    self.assertEqual(op["insert"], 0)
                    self.assertIsInstance(op["document"], OrderedDocument)
                    self.assertEqual(list(op["document"].fields), ["_id", "a"])
                    self.assertEqual(op["document"].fields["a"].size, 16 * 1024 * 1024 - 500)
            self.assertIs(call.expect.fields["acknowledged"], ack)
            self.assertEqual("result" in call.expect.absent, not ack)
            if ack:
                self.assertEqual(call.expect.fields["result"]["insertedCount"], Long(3))
            self.assertEqual(count.request["api"], "mongoc_collection_count_documents")
            self.assertEqual(count.expect.fields["count"], Long(3))
            self.assertEqual(count.request["collection"], create.request["command"]["create"])

    def test_require_the_final_count(self):
        plan, = stable_client.ordinary([p.history(False)])
        with self.assertRaisesRegex(ValueError, "invalid bulk payload"):
            contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook(), "client")
        with self.assertRaises(Unsupported):
            p.history(0)
