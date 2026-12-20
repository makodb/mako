import unittest

import contract
from mongo80.cursor_client import Window
from mongo80.terms import Long, Ref, Unsupported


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
