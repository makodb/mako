from dataclasses import replace
from unittest.mock import Mock
import unittest

import contract
from mongo80.model import Model
from mongo80.terms import Long, Unsupported, Violation, check
from test_wire import response
import wire


class ConcernTests(unittest.TestCase):
    def test_read_level_scope_is_bounded(self):
        m = Model("reads", "c")
        for rc in ({}, {"level": "majority"}, {"level": "local", "afterClusterTime": 10}):
            with self.assertRaises(Unsupported):
                m.issue({"find": "c", "readConcern": rc})
        self.assertEqual([], m.steps)

    def test_explicit_read_level_overrides_collection_only_on_initial_command(self):
        plan = next(h for h in contract.compile_plans("concern") if h.name == "driver-read_concern")
        step = next(s for s in plan.steps if s.command == "find"
                    and s.request.get("collectionReadConcern") == "available"
                    and "readConcern" in s.request["opts"])
        initial, more, _ = (e["command"] for e in step.expect.fields["events"])
        base = {"find": step.request["collection"], "filter": {}, "sort": {"_id": 1}, "batchSize": 2}
        check(initial, {**base, "readConcern": {"level": "local"}}, {})
        for cmd in (base, {**base, "readConcern": {"level": "available"}}):
            with self.assertRaises(Violation):
                check(initial, cmd, {})
        with self.assertRaisesRegex(Violation, "readConcern must be absent"):
            check(more, {"getMore": Long(5), "collection": base["find"], "batchSize": Long(2),
                         "readConcern": {"level": "local"}}, {})

    def test_an_extra_reply_is_detected_without_a_timeout(self):
        first, second, third, read, *_ = contract.compile_plans("concern")[0].steps
        connection = Mock()
        for i, step in enumerate((first, second, third), 1):
            self.assertIsNone(step.expect)
            wire.exchange(connection, i, step, {})
        connection.recv.assert_not_called()
        msg = response({"ok": 1}, response_to=1)
        connection.recv.side_effect = [msg[:4], msg[4:]]
        with self.assertRaisesRegex(Violation, "invalid header"):
            wire.exchange(connection, 4, read, {})

    def test_unconfirmed_writes_cannot_end_a_history(self):
        m = Model("wc", "c")
        write = {"insert": "c", "documents": [{"_id": 1}]}
        for flags, wc in ((2, {"w": 1}), (0, {"w": 0}), (2, {"w": 0, "j": True})):
            with self.assertRaises(Unsupported):
                m.issue({**write, "writeConcern": wc}, flags=flags)
        m.issue({**write, "writeConcern": {"w": 0}}, flags=2)
        with self.assertRaises(Unsupported):
            m.finish()
        m.issue({"find": "c"})
        plan = m.finish()
        bad = replace(plan, steps=plan.steps[:-1])
        with self.assertRaisesRegex(ValueError, "no response"):
            contract.validate([bad], contract.rulebook())

    def test_unacknowledged_application_result_has_no_counts(self):
        c = next(h for h in contract.compile_plans("concern") if h.name == "driver-unacknowledged")
        for step in c.steps:
            if "client.unack" in step.rules:
                fields = step.expect.fields
                self.assertTrue(fields["success"])
                self.assertIn("lsid", fields["events"][0]["command"].absent)
                with self.assertRaises(Violation):
                    check(fields["reply"], {"insertedCount": Long(0)}, {})
