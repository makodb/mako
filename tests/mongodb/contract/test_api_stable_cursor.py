from dataclasses import replace
import unittest
from unittest.mock import patch

from mongo80 import api_stable_cursor as m
from mongo80.terms import Long, Number, OneOf, Violation, fail, ok
import bsoncodec
import driver
import run
import stable_fields


class StableCursor(unittest.TestCase):
    def test_resolve_both_handles_only_after_the_corresponding_finds(self):
        h = m.close(True, driver=True)
        self.assertTrue(h.name.startswith(driver.BOUND_CURSORS))
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            env = {}
            send = driver.live_cursor_command(None, 22051, h, env)
            with self.assertRaises(Violation):
                send(5)
            env["first"] = Long(2**44 + 1)
            self.assertEqual(bsoncodec.decode(send(5))["command"]["cursors"], [env["first"]])
            with self.assertRaises(Violation):
                send(6)
            env["second"] = Long(2**44 + 2)
            ids = bsoncodec.decode(send(6))["command"]["cursors"]
            self.assertEqual(ids, [env["first"], env["second"]])
            self.assertTrue(all(type(x) is Long for x in ids))
            with self.assertRaises(ValueError):
                driver.live_cursor_command(None, 22051, replace(h, steps=h.steps[:-1]), {})

    def test_all_planner_branches_must_succeed(self):
        for mode in m.explain.MODES:
            for driver in (False, True):
                h = m.describe(mode, driver=driver)
                first, empty = [s for s in h.steps if s.command == "explain"]
                for s, count in ((first, 2), (empty, 0)):
                    path, cmd = stable_fields.admitted(s)
                    self.assertEqual(path, "client" if driver else "inline")
                    self.assertNotIn("apiStrict", cmd["explain"])
                    self.assertIs(cmd["apiStrict"], True)
                    self.assertEqual(cmd.get("verbosity"), mode)
                    reply = s.expect.fields["reply"] if driver else s.expect
                    for branch in (reply.choices if type(reply) is OneOf else (reply,)):
                        if mode == "queryPlanner":
                            self.assertIn("executionStats", branch.absent)
                        else:
                            self.assertEqual(branch.fields["executionStats"].fields["nReturned"], Number(count, True))
        self.assertFalse(stable_fields.positive("explain", OneOf((ok(), fail(43)))))
        self.assertFalse(stable_fields.positive("bulkWrite", ok(nErrors=False)))

    def test_retired_and_live_handles_are_distinct(self):
        h = m.close(True, driver=False)
        empty, first, both, again, last = [s for s in h.steps if s.command == "killCursors"]
        self.assertEqual(empty.request["cursors"], [])
        a, b = both.request["cursors"]
        self.assertNotEqual(a, b)
        self.assertEqual(first.expect.fields["cursorsKilled"], [a])
        self.assertEqual(both.expect.fields["cursorsNotFound"], [a])
        self.assertEqual(both.expect.fields["cursorsKilled"], [b])
        self.assertEqual(again.expect.fields["cursorsNotFound"], [a])
        self.assertEqual(last.expect.fields["cursorsNotFound"], [b])
        self.assertFalse(run.independent_tail(h, 3))
        self.assertTrue(run.independent_tail(h, 4))
        self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 4))

    def test_c_checks_continuation_error_code(self):
        h = m.close(False, driver=True)
        more, = (s for s in h.steps if s.command == "getMore")
        result = more.expect.fields
        self.assertFalse(result["success"])
        self.assertEqual(result["error"].fields["code"], 43)
        self.assertEqual(result["reply"].fields["codeName"], "CursorNotFound")
        self.assertIsNone(stable_fields.admitted(more))
