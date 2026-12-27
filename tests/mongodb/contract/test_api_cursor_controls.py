from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import driver
from mongo80 import api_cursor_controls as m
from mongo80.terms import Long, Unsupported, Violation, check
import run


class CursorControls(unittest.TestCase):
    def test_each_control_and_its_settings(self):
        for client in (False, True):
            cases = list(m.histories(driver=client))
            self.assertEqual(len(cases), 20)
            for plan in cases:
                count = int(client and plan.steps[0].command is None)
                calls = plan.steps[count:]
                cfg = plan.steps[0].request["serverApi"] if count else None
                first = calls[2]
                if client:
                    api = m.stable_client.api_fields(cfg)
                    for s in calls:
                        check(api, s.expect.fields["events"][0]["command"].fields, {})
                        self.assertNotIn("apiVersion", s.request["command"])
                    self.assertEqual(calls[-2].expect.fields["error"].fields["code"], 43)
                else:
                    self.assertEqual(calls[-2].expect.fields["code"], 43)
                self.assertTrue(run.independent_tail(plan, count + 3))
                self.assertFalse(run.independent_tail(plan, count + 2))
                self.assertEqual(first.command, "getMore")
        with self.assertRaises(Unsupported):
            m.history("strict", "term", 3, driver=True)

    def test_closed_is_distinct_from_live_and_wrong_batch(self):
        plan = m.history("version", "lastKnownCommittedOpTime", 1, driver=False)
        seed, opened, first, last, repeat, read = plan.steps
        ns = seed.request["$db"] + ".items"
        env = {"handle": Long(9)}
        live = {"id": Long(9), "ns": ns, "nextBatch": m.ROWS[1:2]}
        closed = {"id": Long(0), "ns": ns, "nextBatch": m.ROWS[2:]}
        for step, correct, wrong in ((first, live, closed), (last, closed, live)):
            check(step.expect.fields["cursor"], correct, env)
            for mutation in ({"id": wrong["id"]}, {"nextBatch": wrong["nextBatch"]}):
                with self.assertRaises(Violation):
                    check(step.expect.fields["cursor"], {**correct, **mutation}, env)
        self.assertEqual(last.request, repeat.request)
        check(repeat.expect, {"ok": 0., "code": 43, "codeName": "CursorNotFound", "errmsg": "gone"}, {})
        with self.assertRaises(Violation):
            check(repeat.expect, {"ok": 1., "cursor": closed}, {})
        self.assertFalse(run.independent_tail(replace(plan, steps=(*plan.steps[:-1], first)), 3))

    def test_reuse_same_bound_id_after_exhaustion(self):
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            for h in m.histories(driver=True):
                bindings = {"handle": Long(2**42 + 5)}
                send = driver.live_cursor_command(None, 22051, h, bindings)
                for i, s in enumerate(h.steps):
                    if s.command == "getMore":
                        body = bsoncodec.decode(send(i))["command"]
                        self.assertEqual(body["getMore"], bindings["handle"])
                        self.assertIs(type(body["getMore"]), Long)
