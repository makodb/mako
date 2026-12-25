from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import contract
import driver
from mongo80 import stream_initial as initial
from mongo80.terms import Timestamp, Violation, check


class FirstBatch(unittest.TestCase):
    def test_previous_event_is_bound_before_reopening(self):
        for p, key in zip(initial.histories(), initial.OPTIONS, strict=True):
            timed = key == "startAtOperationTime"
            env = {}
            with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
                encode = driver.live_watch_constraint(None, 22051, p, env)
                with self.assertRaises(Violation):
                    encode(10)
                env.update(previousEvent={"value": 7}, previousTime=Timestamp(9 << 32))
                opts = bsoncodec.decode(encode(10))["opts"]
                self.assertEqual(opts[key], env["previousTime" if timed else "previousEvent"])
                self.assertEqual(set(initial.OPTIONS).intersection(opts), {key})
            batches = p.steps[10].expect.fields["batches"]
            self.assertEqual(batches[0]["count"], 3 if timed else 2)
            ready = {"success": True, "events": [], "token": None if timed else env["previousEvent"]}
            check(p.steps[12].expect, ready, env)
            with self.assertRaises(Violation):
                check(p.steps[12].expect, {**ready, "token": {"page": 3}}, env)
            self.assertFalse(any(step.command for step in p.steps[12:-2]))

    def test_bound_requests_must_come_from_the_registered_history(self):
        plan = next(initial.histories())
        opening = plan.steps[10]
        req = {**opening.request, "opts": {"startAfter": {"copied": 1}}}
        altered = replace(plan, steps=(*plan.steps[:10], replace(opening, request=req), *plan.steps[11:]))
        with self.assertRaisesRegex(ValueError, "initial change stream batch"):
            driver.live_watch_constraint(None, 22051, altered, {})
        with self.assertRaisesRegex(ValueError, "initial change stream batch"):
            contract.validate([altered], contract.rulebook(), "client")
