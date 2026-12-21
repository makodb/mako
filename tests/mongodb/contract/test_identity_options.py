from dataclasses import replace
import unittest

import contract
from mongo80 import identity_options as cases
from mongo80.terms import FreshPassword, Number, Violation, check


class AccountOptions(unittest.TestCase):
    def test_only_the_requested_projection_exposes_mechanisms(self):
        selected = cases.hello(True)
        ordinary = cases.hello(False)
        result = {"ok": 1, "isWritablePrimary": True, "minWireVersion": 0, "maxWireVersion": 25,
                  "maxBsonObjectSize": 1, "maxMessageSizeBytes": 2, "maxWriteBatchSize": 3}
        check(ordinary.expect, result, {})
        with self.assertRaises(Violation):
            check(selected.expect, result, {})
        complete = {**result, cases.MECHS: [cases.SHA256]}
        check(selected.expect, complete, {})
        with self.assertRaises(Violation):
            check(ordinary.expect, complete, {})
        with self.assertRaises(Violation):
            check(selected.expect, {**complete, cases.MECHS: [cases.SHA256, "extra"]}, {})

    def test_private_setup_and_foreign_owner_controls(self):
        plan = cases.secure()
        self.assertEqual(plan.profile, "secure")
        self.assertIs(type(plan.steps[1].request["pwd"]), FreshPassword)
        self.assertEqual([s.expect.fields["code"] for s in plan.steps[4::2]], [Number(13, True)] * 3)
        self.assertTrue(all(s == cases.hello(True) for s in plan.steps[5::2]))
        modified = replace(plan.steps[4], request={"killAllSessions": [], "$db": "admin"})
        altered = replace(plan, steps=(*plan.steps[:4], modified, *plan.steps[5:]))
        with self.assertRaisesRegex(ValueError, "private account"):
            contract.validate([altered], contract.rulebook())

    def test_application_events_and_transaction_persistence(self):
        calls = cases.client().steps[-3:]
        for call, present in zip(calls, [False, True, False], strict=True):
            event, = call.expect.fields["events"]
            self.assertEqual(event["name"], "hello")
            self.assertEqual(cases.MECHS in event["command"].fields, present)
            self.assertNotIn("pwd", event["command"].fields)
        plan = cases.transactions()
        self.assertEqual(plan.profile, "replica")
        observed = []
        for i, step in enumerate(plan.steps):
            if "txn.comment" not in step.rules:
                continue
            batch = plan.steps[i + 1].expect.fields["cursor"].fields["firstBatch"]
            observed.append((step.command, step.request["comment"]["publish"], [row["_id"] for row in batch]))
        self.assertEqual(observed, [("abortTransaction", False, [1]), ("commitTransaction", True, [1, 3])])
