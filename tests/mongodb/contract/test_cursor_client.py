from dataclasses import replace
import unittest

import contract
import driver_model
from mongo80 import descriptions
from mongo80.cursor_client import Window, replies
from mongo80.terms import Long, Ref, Unsupported, Violation, check


class WindowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name: p.steps for p in contract.compile_plans("cursors")}

    def test_resize_is_local_until_refresh_and_uses_remaining_limit(self):
        steps = self.plans["driver-window_resize"]
        selected = [s for s in steps if s.request["api"] == "mongoc_cursor_next"]
        self.assertEqual([s.command for s in selected], ["find", None, "getMore", None, None, None])
        self.assertEqual([s.expect.fields["row"]["_id"] for s in selected[:-1]], [1, 2, 3, 4, 5])
        self.assertIn("row", selected[-1].expect.absent)
        refresh = selected[2].expect.fields["events"][0]["command"]
        self.assertEqual(refresh.fields["getMore"], Ref("cursor"))
        self.assertIs(type(refresh.fields["batchSize"]), Long)
        self.assertEqual(refresh.fields["batchSize"], 4)
        setters = [s for s in steps if s.request["api"] == "mongoc_cursor_set_limit"]
        self.assertEqual([s.expect.fields["accepted"] for s in setters], [True, False])
        self.assertTrue(all(s.expect.fields["events"] == [] for s in setters))
        self.assertEqual([s.expect.fields["limit"] for s in steps if "limit" in s.expect.fields],
                         [0, 6, 6, 6, 6])

    def test_single_batch_negative_limit_survives_public_getter(self):
        steps = self.plans["driver-window_single"]
        events = [e for s in steps for e in s.expect.fields["events"]]
        self.assertEqual([e["name"] for e in events], ["insert", "find"])
        request = events[-1]["command"]
        self.assertIs(request.fields["singleBatch"], True)
        self.assertEqual(request.fields["limit"], 2)
        self.assertIn("batchSize", request.absent)
        self.assertEqual([s.expect.fields["limit"] for s in steps if "limit" in s.expect.fields], [0, -2, -2])
        self.assertEqual([s.expect.fields["advanced"] for s in steps if "advanced" in s.expect.fields],
                         [True, True, False])
        self.assertTrue(all(s.expect.fields["id"] == 0 for s in steps if "id" in s.expect.fields))

    def test_server_id_clears_before_local_exhaustion_and_late_error(self):
        steps = self.plans["driver-window_unlimited"]
        self.assertEqual([s.command for s in steps if s.command], ["insert", "find", "getMore", "getMore"])
        ids = [s.expect.fields["id"] for s in steps if "id" in s.expect.fields]
        self.assertEqual(ids[0], 0)
        self.assertEqual(ids[2:5], [Ref("cursor")] * 3)
        self.assertEqual(ids[5:], [0, 0])
        states = [s.expect.fields["more"] for s in steps if "more" in s.expect.fields]
        self.assertEqual(states[-3:], [True, False, False])
        failed = [s.expect.fields["failed"] for s in steps if "failed" in s.expect.fields]
        self.assertEqual(failed[-2:], [False, True])
        self.assertEqual(steps[-1].request["api"], "mongoc_cursor_destroy")
        self.assertFalse(steps[-1].expect.fields["events"])

    def test_profile_rejects_invalid_transitions_and_leaks(self):
        c = Window("negative")
        with self.assertRaises(Unsupported):
            c.advance()
        c.insert([{"_id": 1}])
        c.open()
        for call in (c.close, c.finish, lambda: c.set_limit(True), lambda: c.batch(0)):
            with self.assertRaises(Unsupported):
                call()
        c.advance()
        c.advance()
        c.close()
        with self.assertRaises(Unsupported):
            c.close()

    def test_clone_reissues_find_and_preserves_original_batch(self):
        for profile in descriptions.PROFILES:
            steps = self.plans["driver-window_owner_" + profile]
            events = [e["command"].fields for s in steps for e in s.expect.fields["events"]]
            self.assertEqual([next(iter(e)) for e in events], ["insert", "find", "find", "getMore"])
            self.assertEqual(events[1]["filter"], events[2]["filter"])
            self.assertEqual([e["batchSize"] for e in events[1:]], [3, 7, 3])
            self.assertEqual(events[3]["getMore"], Ref("cursor"))
            calls = [s for s in steps if s.request["api"] == "mongoc_cursor_next" and s.expect.fields["advanced"]]
            observed = [(s.request.get("cursorCopy", False), s.expect.fields["row"]["_id"]) for s in calls]
            self.assertEqual(observed, [(False, 2), (False, 3), (True, 2), (True, 3), (True, 4),
                                        (True, 5), (False, 4), (False, 5)])
            with self.assertRaises(Violation):
                check(calls[2].expect.fields["row"], calls[1].expect.fields["row"], {})

    def test_server_assignment_survives_invalid_setters_and_eof(self):
        steps = self.plans["driver-window_owner_standalone"]
        accepted = [s.expect.fields["accepted"] for s in steps if s.request["api"] == "mongoc_cursor_set_server_id"]
        self.assertEqual(accepted, [False, True, False, False])
        env = {descriptions.IDENTITY.name: Long(4), descriptions.ADDRESS.name: "127.0.0.1:9"}
        for key, wrong in (("server", Long(6)), ("host", "127.0.0.1:8")):
            last = [s for s in steps if key in s.expect.fields][-1]
            with self.assertRaises(Violation):
                check(last.expect.fields[key], wrong, env)

    def test_only_completed_batches_deliver_rows_locally(self):
        p = replies()
        self.assertIn(p, driver_model.local_plans())
        self.assertEqual([s.expect.fields["row"]["_id"] for s in p.steps if s.expect.fields.get("advanced")],
                         [7, 2])
        failed = [s for s in p.steps if s.expect.fields.get("failed")]
        self.assertEqual(len(failed), 10)
        with self.assertRaises(Violation):
            check(failed[0].expect, {"events": [], "failed": True, "message": "cursor", "invalidCursor": False}, {})

    def test_reject_missing_clone_and_unreviewed_reply(self):
        p = next(p for p in contract.compile_plans("cursors") if p.name == "driver-window_owner_replica")
        calls = tuple(s for s in p.steps if s.request["api"] != "mongoc_cursor_clone")
        with self.assertRaisesRegex(ValueError, "cursor ownership"):
            contract.validate([replace(p, steps=calls)], contract.rulebook(), "client")
        p = replies()
        step = replace(p.steps[0], request={**p.steps[0].request, "opts": {"serverId": 1}})
        with self.assertRaisesRegex(ValueError, "cursor reply"):
            contract.validate([replace(p, steps=(step,) + p.steps[1:])], contract.rulebook(), "client")
