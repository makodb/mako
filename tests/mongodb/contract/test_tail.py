import unittest

import contract
from mongo80.tail import Tail
from mongo80.tail_client import Cursor
from mongo80.terms import Long, Ref, Unsupported, Violation, check


class TailTests(unittest.TestCase):
    def test_filtered_tail_preserves_handle_and_position_across_empty_batches(self):
        plan = next(p for p in contract.compile_plans("tail") if p.name == "capped_tail_await")
        more = [s for s in plan.steps if s.command == "getMore" and "tail.follow" in s.rules]
        self.assertEqual([s.request["maxTimeMS"] for s in more], [50, 15, 25, 40, 40, 20])
        replies = [s.expect.fields["cursor"] for s in more]
        self.assertEqual([[d["_id"] for d in c.fields["nextBatch"]] for c in replies],
                         [[6], [], [], [3], [9, 4], []])
        for cursor in replies:
            self.assertEqual(cursor.fields["id"], Ref("tail"))
        expected = replies[1]
        value = {"ns": expected.fields["ns"], "id": Long(8), "nextBatch": []}
        check(expected, value, {"tail": Long(8)})
        for wrong in (Long(0), Long(9), 8):
            with self.assertRaises(Violation):
                check(expected, {**value, "id": wrong}, {"tail": Long(8)})

    def test_stale_position_and_unclosed_tail_have_no_prediction(self):
        t = Tail("negative")
        t.store.create()
        t.store.insert(42)
        t.open({}, False)
        with self.assertRaises(Unsupported):
            t.finish()
        with self.assertRaises(Unsupported):
            t.more(timeout=10)
        t.store.m.state.data.clear()
        with self.assertRaises(Unsupported):
            t.more()
        t.close()
        with self.assertRaises(Unsupported):
            t.more()

    def test_getters_are_local_and_wait_settings_freeze_on_first_next(self):
        c = Cursor("local")
        c.create()
        c.insert([{"_id": 1}])
        c.open(True)
        c.set_timeout(8)
        c.advance()
        c.set_timeout(90)
        self.assertEqual(c.timeout, 8)
        c.advance()
        self.assertIsNone(c.current)
        with self.assertRaises(Unsupported):
            c.finish()
        c.close()
        plan = c.finish()
        events = [e for call in plan.steps for e in call.expect.fields["events"]]
        self.assertEqual([e["name"] for e in events], ["create", "insert", "find", "getMore", "killCursors"])
        poll = events[-2]["command"]
        self.assertEqual(poll.fields["maxTimeMS"], Long(8))
        self.assertIn("maxAwaitTimeMS", poll.absent)
        self.assertIn("maxTimeMS", events[2]["command"].absent)

    def test_empty_c_next_returns_no_row_but_can_continue(self):
        for history in contract.compile_plans("tail"):
            if not history.name.startswith("driver-"):
                continue
            calls = [s for s in history.steps if s.request["api"] == "mongoc_cursor_next"]
            self.assertEqual([s.expect.fields["advanced"] for s in calls], [True, False, True])
            self.assertIn("row", calls[1].expect.absent)
            cmd = calls[1].expect.fields["events"][0]["command"]
            if history.name.endswith("poll"):
                self.assertIn("maxTimeMS", cmd.absent)
            else:
                self.assertIn("maxTimeMS", cmd.fields)
