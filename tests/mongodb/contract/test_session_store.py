from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import run
import wire
from mongo80 import replica, session_store as store
from mongo80.terms import Binary, Long, Millis, Violation, check


class SessionStoreTests(unittest.TestCase):
    def setUp(self):
        self.plan = store.synced(True)
        self.env = {"session1": Binary(bytes(range(16)), 4), store.OWNER.name: Binary(bytes(range(32)))}
        self.identity = {"id": self.env["session1"], "uid": self.env[store.OWNER.name]}
        self.row = {"_id": self.identity, "lastUse": Millis(123)}
        self.step, = [step for step in self.plan.steps if "session.sync" in step.rules]

    @staticmethod
    def reply(*rows, ns=store.NS):
        return {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": list(rows)}}

    def test_uuid_owner_and_date_after_reopen(self):
        restart, = [s for s in self.plan.steps if s.reopen_before]
        self.assertEqual(set(restart.preserve), set(self.env))
        restored, = [s for s in self.plan.steps if "session.reopen" in s.rules]
        self.assertIsNone(restored.pending)
        check(restored.expect, self.reply(self.row), self.env)
        for diff in ({"_id": {**self.identity, "id": store.UNUSED}},
                     {"_id": {**self.identity, "uid": Binary(bytes(32))}}, {"lastUse": 123}):
            with self.assertRaises(Violation):
                check(restored.expect, self.reply({**self.row, **diff}), self.env)
        for invalid in (self.reply(), self.reply(self.row, self.row), self.reply(self.row, ns="config.other")):
            with self.assertRaises(Violation):
                check(restored.expect, invalid, self.env)

    def test_only_wait_for_an_empty_result_on_the_named_collection(self):
        with patch.object(wire.time, "sleep") as delay, patch.object(
                wire, "observe", side_effect=[self.reply(), self.reply(self.row)]):
            wire.exchange(None, 1, self.step, self.env)
            delay.assert_called_once()
        for bad in ({"ok": 0}, self.reply(ns="wrong.db"), self.reply({}), self.reply(self.row, self.row)):
            with patch.object(wire, "observe", side_effect=[bad]) as obs, self.assertRaises(Violation):
                wire.exchange(None, 1, self.step, self.env)
            obs.assert_called_once()
        with patch.object(wire, "observe", return_value=self.reply()), patch.object(
                wire.time, "monotonic", side_effect=[0, 31]), self.assertRaisesRegex(TimeoutError, "session"):
            wire.exchange(None, 1, self.step, self.env)

    def test_private_profile_rejects_schedule_or_binding_changes(self):
        for step in self.plan.steps:
            if step.pending or step.reopen_before:
                changed = replace(step, pending=None) if not step.reopen_before else replace(step, preserve=())
                malformed = replace(self.plan, steps=tuple(changed if s is step else s for s in self.plan.steps))
                with self.assertRaisesRegex(ValueError, "session store schedule"):
                    contract.validate([malformed], contract.rulebook())
        selected = run.selected("session-store", self.plan.name)
        self.assertEqual(selected, [store.bootstrap(), self.plan])
        self.assertEqual(list(run.deployments(selected)), [(replica.STORE, selected)])

    def test_driver_list_is_scoped_to_unused_session(self):
        client, = store.clients()
        self.assertEqual(client.profile, "replica")
        self.assertEqual(len(client.steps), 2)
        for i, step in enumerate(client.steps):
            self.assertEqual(step.request["database"] + "." + step.request["collection"], store.NS)
            self.assertEqual(step.request["pipeline"],
                             [{store.STAGE: {"allUsers": True} if i else {}}, {"$match": {"_id.id": store.UNUSED}}])
            self.assertEqual(step.expect.fields["rows"], [])
