from dataclasses import replace
import unittest

import contract
from mongo80 import owners, partition_atomic as atomic
from mongo80.terms import Violation, check


class AtomicOwnersTests(unittest.TestCase):
    def test_one_owner_receives_each_change(self):
        plan = atomic.history()
        changes = [i for i, step in enumerate(plan.steps) if "partition.atomic" in step.rules]
        self.assertEqual(len(changes), 14)
        for offset, i in enumerate(changes):
            step, config, east = plan.steps[i:i+3]
            self.assertTrue(config.on_member)
            self.assertIs(type(east), owners.DataStep)
            key, inserted = (0, 3) if offset < 7 else (20, 41)
            target, other = (east, config) if key == 0 else (config, east)
            docs = {r["_id"]: r for r in target.expect.fields["cursor"].fields["firstBatch"]}
            other_rows = other.expect.fields["cursor"].fields["firstBatch"]
            self.assertFalse({key, inserted}.intersection(d["_id"] for d in other_rows))
            self.assertEqual(inserted in docs, offset % 7 >= 3)
            self.assertEqual(key in docs, offset % 7 < 5)
            if offset % 7 == 3:
                self.assertEqual(step.expect.fields["lastErrorObject"].fields["upserted"], inserted)
            if offset % 7 in (2, 6):
                self.assertIsNone(step.expect.fields["value"])

    def test_return_image_and_command_identity(self):
        plan = atomic.client()
        calls = [s for s in plan.steps if "client.partition_atomic" in s.rules]
        self.assertEqual(len(calls), 14)
        for step in calls:
            event, = step.expect.fields["events"]
            self.assertEqual(event["database"], step.request["database"])
            self.assertEqual(event["command"].fields["query"], step.request["filter"])
        result = calls[1].expect.fields["reply"].fields["value"]
        check(result, {"label": "owner"}, {})
        for altered in ({"label": "old"}, {"_id": 0, "label": "owner"}, None):
            with self.assertRaises(Violation):
                check(result, altered, {})
        with self.assertRaises(ValueError):
            contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook(), "client")
