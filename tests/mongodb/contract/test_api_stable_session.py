from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import driver
from mongo80 import api_stable_session as m
from mongo80.terms import Binary, Long, Number, Violation
import run
import stable_fields


class StableSession(unittest.TestCase):
    def test_child_refresh_and_end_are_separate(self):
        for label in m.CASES:
            h = m.history(label, driver=False)
            self.assertNotIn("apiVersion", h.steps[0].request)
            self.assertTrue(all(s.request["apiStrict"] is True for s in h.steps[1:]))
            refresh = [s for s in h.steps if s.command == "refreshSessions"]
            end = [s for s in h.steps if s.command == "endSessions"]
            control = end[-1]
            self.assertEqual(control.expect.fields["ok"], Number(1))
            self.assertEqual(control.request["endSessions"][0], h.steps[1].request["lsid"])
            self.assertNotIn("lsid", h.steps[-1].request)
            if label == "number":
                self.assertEqual(refresh[0].expect.fields["code"], 72)
            else:
                self.assertIsNotNone(stable_fields.admitted(refresh[0]))
            if label in ("uuid", "pair", "number"):
                self.assertEqual(end[0].request["endSessions"], refresh[0].request["refreshSessions"])
                self.assertEqual(end[0].expect.fields["code"], 72)
                self.assertEqual(refresh[-1].request["refreshSessions"], control.request["endSessions"])
                self.assertTrue(run.independent_tail(h, 5))
                self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 5))

    def test_same_owner_on_the_c_path(self):
        h = m.history("pair", driver=True)
        self.assertTrue(h.name.startswith(driver.SESSION_PREFIX))
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            env = {}
            send = driver.live_session_selector(None, 22051, h, env)
            with self.assertRaises(Violation):
                send(2)
            owner = Binary(bytes.fromhex("9d77806ba0bb40ff851a4fc94ba36022"), 4)
            env[m.child.SID.name] = owner
            trial = bsoncodec.decode(send(2))["command"]
            who, = trial["refreshSessions"]
            self.assertEqual(who["id"], owner)
            self.assertIs(type(who["txnNumber"]), Long)
            self.assertTrue(trial["apiStrict"])
            self.assertEqual(bsoncodec.decode(send(4))["command"]["endSessions"], [who])
            self.assertEqual(bsoncodec.decode(send(7))["command"]["endSessions"][0]["id"], owner)
            with self.assertRaises(ValueError):
                driver.live_session_selector(None, 22051, replace(h, steps=h.steps[:-1]), env)
