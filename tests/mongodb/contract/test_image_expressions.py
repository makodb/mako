"""Require each returned expression on the correct image and a separate read of storage."""

from copy import deepcopy
import unittest

from mongo80 import find_expressions, image_expressions as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ImageExpressions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = list(cases.histories())
        cls.clients = list(stable_client.ordinary(cases.clients()))

    def test_each_projected_value_and_readback(self):
        self.assertEqual(len(self.plans), 151)
        for plan, client, find in zip(self.plans, self.clients, find_expressions.histories(), strict=True):
            self.assertEqual(client.name, "driver-" + plan.name)
            self.assertEqual(len(plan.steps), 7)
            self.assertEqual(len(client.steps), 7)
            original, = plan.steps[0].request["documents"]
            expected, = rows(find.steps[1])
            for pos, marker in ((1, 1), (3, 2), (5, None)):
                step, read = plan.steps[pos:pos + 2]
                call, client_read = client.steps[pos:pos + 2]
                self.assertIn(cases.RULE, step.rules)
                self.assertIn(cases.CLIENT, call.rules)
                self.assertEqual(call.request["api"], "mongoc_collection_find_and_modify_with_opts")
                event, = call.expect.fields["events"]
                self.assertEqual(event["name"], "findAndModify")
                self.assertTrue(same_pattern(event["command"].fields["fields"], step.request["fields"]))
                self.assertEqual(step.request.get("new", False), marker == 2)
                self.assertEqual(step.request.get("remove", False), marker is None)
                image = {**expected, "reported": 2} if marker != 1 else expected
                self.assertTrue(same_pattern(step.expect.fields["value"], image), plan.name)
                self.assertTrue(same_pattern(call.expect.fields["reply"], step.expect), plan.name)
                stored = [{**original, "imageTag": marker}] if marker else []
                self.assertTrue(same_pattern(rows(read), stored))
                self.assertTrue(same_pattern(client_read.expect.fields["rows"], stored))

    def test_reject_stale_image_and_deleted_row(self):
        seed, old, _, new, read, removed, end = self.plans[0].steps
        with self.assertRaises(Violation):
            check(old.expect.fields["value"], new.expect.fields["value"], {})
        stale = deepcopy(removed.expect.fields["value"])
        stale["reported"] = 1
        with self.assertRaises(Violation):
            check(removed.expect.fields["value"], stale, {})
        with self.assertRaises(Violation):
            check(rows(end), rows(read), {})
        with self.assertRaises(Violation):
            check(rows(read), seed.request["documents"], {})
