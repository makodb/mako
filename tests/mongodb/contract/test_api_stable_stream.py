from dataclasses import replace
import unittest
from unittest.mock import patch

from mongo80 import api_stable_stream as m
from mongo80.terms import Bind, CollectionOf, Kind, Long, Ref, Violation, check
import bsoncodec
import driver
import run


class StableStream(unittest.TestCase):
    def test_bind_controller_to_live_database_cursor_and_namespace(self):
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            for h in m.histories(driver=True):
                env = {}
                self.assertTrue(h.name.startswith(driver.BOUND_CURSORS))
                send = driver.live_cursor_command(None, 22051, h, env)
                i = next(i for i, s in enumerate(h.steps) if s.command == "getMore")
                with self.assertRaises(Violation):
                    send(i)
                env["watch"] = Long(2**48)
                if h.name.endswith("_database"):
                    with self.assertRaises(Violation):
                        send(i)
                    env["scope"] = m.database("database", True) + ".$cmd.aggregate"
                body = bsoncodec.decode(send(i))["command"]
                self.assertEqual(body["getMore"], env["watch"])
                self.assertIs(type(body["getMore"]), Long)
                if "scope" in env:
                    self.assertEqual(body["collection"], "$cmd.aggregate")
                    closed = bsoncodec.decode(send(i + 2))["command"]
                    self.assertEqual(closed["killCursors"], body["collection"])
                with self.assertRaises(ValueError):
                    driver.live_cursor_command(None, 22051, replace(h, steps=h.steps[:-1]), {})

    def test_waits_retain_handle_namespace_and_token(self):
        for whole in (True, False):
            h = m.watch(whole, driver=False)
            waits = [step for step in h.steps if step.command == "getMore"]
            self.assertEqual(tuple(s.request["maxTimeMS"] for s in waits), m.BUDGETS)
            for s in waits:
                cur = s.expect.fields["cursor"].fields
                self.assertEqual(cur["nextBatch"], [])
                self.assertEqual(cur["id"], s.request["getMore"])
                self.assertIs(cur["postBatchResumeToken"], Kind.TOKEN)
                self.assertEqual(s.request["collection"], h.steps[-2].request["killCursors"])
                if whole:
                    self.assertIsInstance(s.request["collection"], CollectionOf)
                    self.assertEqual(cur["ns"], s.request["collection"].namespace)
            first = 4 if whole else 3
            self.assertFalse(run.independent_tail(h, first - 1))
            self.assertTrue(run.independent_tail(h, first))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), first))

    def test_expanded_scope_control_changes_only_one_stage_option(self):
        h = m.watch(True, driver=True)
        bad, good = [step for step in h.steps if step.command == "aggregate"]
        self.assertEqual(bad.expect.fields["reply"].fields["code"], 323)
        self.assertTrue(good.expect.fields["success"])
        trial, control = [s.expect.fields["events"][0]["command"].fields for s in (bad, good)]
        self.assertEqual(trial["pipeline"], [{"$changeStream": {"showExpandedEvents": True}}])
        self.assertEqual(control["pipeline"], [{"$changeStream": {}}])
        self.assertEqual({**trial, "pipeline": control["pipeline"]}, control)
        self.assertTrue(run.independent_tail(h, 3))

    def test_unassigned_code_must_agree_with_c_error(self):
        call = m.ordinary(True, driver=True).steps[3]
        result = call.expect.fields
        code = result["reply"].fields["code"]
        self.assertIsInstance(code, Bind)
        self.assertEqual(result["error"].fields["code"], Ref(code.name))
        env = {}
        check(result["reply"], {"ok": 0., "code": 99, "errmsg": "test"}, env)
        error = {"domain": "server", "code": 99, "message": "test"}
        check(result["error"], error, env)
        with self.assertRaises(Violation):
            check(result["error"], {**error, "code": 42}, env)
        self.assertNotIn("maxTimeMS", m.ordinary(False, driver=False).steps[2].request)
