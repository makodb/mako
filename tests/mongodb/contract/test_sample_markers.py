from dataclasses import replace
import unittest

import contract
from mongo80 import replica, sample_markers as marks
from mongo80.terms import Millis, Number, Violation, check


class MarkedSamples(unittest.TestCase):
    def test_each_stored_write_is_a_single_item_from_the_input_batch(self):
        plan = marks.marked("update")
        step = next(s for s in plan.steps if s.command == "update")
        first, second = step.request["updates"]
        waits = [s for s in plan.steps if marks.WAIT in s.rules]
        self.assertEqual(len(waits), 2)
        self.assertTrue(step.on_member)
        self.assertFalse(step.pending)
        self.assertEqual(plan.profile, replica.ROUTER)
        for wait, expected, other in zip(waits, (first, second), (second, first)):
            self.assertFalse(wait.on_member)
            row, = wait.expect.fields["cursor"].fields["firstBatch"]
            uid = marks.marker("insert")
            env = {row.fields["collectionUuid"].name: uid}
            doc = {"_id": expected["sampleId"], "ns": row.fields["ns"], "cmdName": "update",
                   "collectionUuid": uid, "expireAt": Millis(2000),
                   "cmd": {"update": "docs", "updates": [expected]}}
            check(row, doc, env)
            for change in ({"_id": other["sampleId"]}, {"collectionUuid": marks.marker("count")},
                           {"cmd": step.request}, {"cmd": {"update": "docs", "updates": [other]}}):
                with self.assertRaises(Violation):
                    check(row, {**doc, **change}, env)

    def test_marker_routes_and_timing_controls_are_fixed(self):
        plan = marks.marked("delete")
        for field in ("delete", "setParameter"):
            altered = tuple(replace(s, on_member=False) if s.command == field else s for s in plan.steps)
            with self.assertRaisesRegex(ValueError, "sample"):
                contract.validate([replace(plan, steps=altered)], contract.rulebook())

    def test_dispatch_predicate_is_not_the_sampled_client_predicate(self):
        for op in marks.WRITES:
            plan = marks.forwarded(op)
            sent = next(s for s in plan.steps if "sampler.original" in s.rules)
            wait = next(s for s in plan.steps if marks.WAIT in s.rules)
            row, = wait.expect.fields["cursor"].fields["firstBatch"]
            client = row.fields["cmd"]
            self.assertEqual(sent.request[marks.QUERY], marks.CLIENT_QUERY)
            self.assertEqual(sent.request[marks.COLLATION], marks.CLIENT_COLLATION)
            with self.assertRaises(Violation):
                check(client, sent.request, {})
            if op != "findAndModify":
                field = op + "s"
                item = sent.request[field][0]
                self.assertEqual(item["q"], marks.TARGET)
                fixed = {**item, "q": marks.CLIENT_QUERY, "collation": marks.CLIENT_COLLATION}
                check(client, {**sent.request, field: [fixed]}, {})
                with self.assertRaises(Violation):
                    check(client, {**sent.request, field: [{**fixed, "collation": {}}]}, {})

    def test_forwarded_insert_has_no_matching_phase(self):
        plan = marks.insert_forward()
        sent, read = plan.steps[-2:]
        first, second, before = plan.steps[-5:-2]
        for field, bad in ((marks.QUERY, first), (marks.COLLATION, second)):
            self.assertTrue(bad.on_member)
            self.assertEqual(bad.expect.fields["code"], Number(14, True))
            self.assertEqual(bad.request, {**sent.request, field: 1})
        self.assertFalse(before.on_member)
        self.assertEqual(before.expect.fields["cursor"].fields["firstBatch"], [])
        self.assertTrue(sent.on_member)
        self.assertFalse(read.on_member)
        self.assertEqual(sent.request[marks.COLLATION], marks.CLIENT_COLLATION)
        self.assertTrue(all(row["x"] != sent.request[marks.QUERY]["x"] for row in marks.DOCS))
        self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], marks.DOCS)

    def test_no_identifier_reuse(self):
        ids = []
        for op in (*marks.READS, *marks.WRITES, "insert", "bulkWrite"):
            for i in range(2):
                ids.append(marks.marker(op, i))
        self.assertEqual(len(ids), len(set(ids)))
