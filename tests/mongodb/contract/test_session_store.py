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
                             [{store.STAGE: {"allUsers": True} if i else {}}, {"$match": {"_id.id": store.LIST_ONLY}}])
            self.assertEqual(step.expect.fields["rows"], [])

    def test_control_identifier_is_reserved_for_session_listing_filters(self):
        self.assertNotEqual(store.LIST_ONLY, store.UNUSED)
        self.assertEqual(store.LIST_ONLY.subtype, 4)
        self.assertEqual(len(store.LIST_ONLY.data), 16)
        self.assertEqual(store.LIST_ONLY.data[6] >> 4, 4)

        def locations(value, path=()):
            if type(value) is dict:
                for key, item in value.items():
                    yield from locations(item, (*path, key))
            elif type(value) in (tuple, list):
                for i, item in enumerate(value):
                    yield from locations(item, (*path, i))
            elif value == store.LIST_ONLY:
                yield path

        stages = {store.STAGE, "$listLocalSessions"}
        seen = set()
        for plan in contract.compile_plans("all"):
            for step in plan.steps:
                for path in locations(step.request):
                    self.assertEqual(step.command, "aggregate", plan.name)
                    self.assertEqual(path[-2:], ("$match", "_id.id"), plan.name)
                    self.assertEqual(path[-4], "pipeline", plan.name)
                    pipeline = step.request
                    for item in path[:-3]:
                        pipeline = pipeline[item]
                    matches = {key for d in pipeline for key in d} & stages
                    self.assertEqual(len(matches), 1, plan.name)
                    seen.update(matches)
        self.assertEqual(seen, stages)

    def test_unseen_session_is_checked_in_both_listings_on_fresh_members(self):
        deployments = list(run.deployments(run.selected("session-store", None)))
        for plan in store.unknowns():
            with self.subTest(name=plan.name):
                self.assertIn((replica.STORE, [store.bootstrap(), plan]), deployments)
                self.assertEqual(len(plan.steps), 13)
                for index in (3, 4, 6, 11):
                    step = plan.steps[index - 1]
                    ns = "admin.$cmd.aggregate" if index in (3, 6) else store.NS
                    empty = self.reply(ns=ns)
                    row = {**self.row, "_id": {**self.identity, "id": store.UNUSED}}
                    single = self.reply(row, ns=ns)
                    fresh = index in (6, 11) and plan.name.endswith(("_single", "_duplicates", "_mixed"))
                    self.assertEqual(run.independent_tail(plan, index), fresh)
                    check(step.expect, single if fresh else empty, self.env)
                    with self.assertRaises(Violation):
                        check(step.expect, empty if fresh else single, self.env)
                    if fresh:
                        wrong = {**row, "_id": {**row["_id"], "uid": Binary(bytes(32))}}
                        for rows in ((row, row), (self.row,), (wrong,), ({**row, "lastUse": 123},)):
                            with self.assertRaises(Violation):
                                check(step.expect, self.reply(*rows, ns=ns), self.env)
                    if fresh and not plan.name.endswith("_mixed"):
                        self.assertEqual(step.review.rule, "session.refresh_missing")
                        check(step.review.expect, empty, self.env)
                        with self.assertRaises(Violation):
                            check(step.review.expect, single, self.env)
                    else:
                        self.assertIsNone(step.review)
                self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 6))
                self.assertFalse(run.independent_tail(plan, 9))
