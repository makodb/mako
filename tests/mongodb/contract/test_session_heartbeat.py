from dataclasses import replace
import unittest

import contract
from mongo80 import session_heartbeat as model
from mongo80.terms import Binary, Long, Timestamp, Violation, check
import session_heartbeat_target as target
import wire


def clock(value):
    return {"clusterTime": Timestamp(value), "signature": {"keyId": Long(2), "hash": Binary(b"x" * 20)}}


class MonitorClock(unittest.TestCase):
    def test_command_barrier_and_typed_schedules(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, model.histories())
        for plan in plans:
            self.assertEqual([s.command for s in plan.steps if s.command], ["ping", "insert", "ping"])
            with self.assertRaises(ValueError):
                target.observe(None, 24234, replace(plan, steps=plan.steps[:-1]))
            first, final = [s for s in plan.steps if s.command == "ping"]
            event = first.expect.fields["events"][0]["command"]
            if model.pooled(plan):
                check(event, {"ping": 1}, {})
                public = first.review.expect.fields["events"][0]["command"]
                check(public, {"ping": 1, "$clusterTime": clock(2)}, {})
                with self.assertRaises(Violation):
                    check(public, {"ping": 1}, {})
            else:
                with self.assertRaises(Violation):
                    check(event, {"ping": 1}, {})
            self.assertIn("heartbeat", final.expect.fields)

    def test_new_clock_required_on_heartbeat_reply_but_not_forwarded(self):
        first, writer, final = model.history(False).steps
        bindings = {}
        check(first.expect.fields["reply"], {"ok": 1.0, "$clusterTime": clock(2)}, bindings)
        write = writer.expect.fields["clocks"][0]
        with self.assertRaises(Violation):
            check(write, {"$clusterTime": clock(2)}, bindings)
        check(write, {"$clusterTime": clock(3)}, bindings)
        beat = final.expect.fields["heartbeat"]
        value = {"sentClusterTime": False, "reply": {"ok": 1.0, "$clusterTime": clock(3)}}
        check(beat, value, bindings)
        for variant in ({"sentClusterTime": True}, {"reply": None}, {"reply": {"ok": 1, "$clusterTime": clock(2)}}):
            with self.assertRaises(Violation):
                check(beat, {**value, **variant}, bindings)
        sent = final.expect.fields["events"][0]["command"]
        check(sent, {"ping": 1, "$clusterTime": clock(2)}, bindings)
        with self.assertRaises(Violation):
            check(sent, {"ping": 1, "$clusterTime": clock(3)}, bindings)

    def test_observer_reads_actual_heartbeat_body(self):
        hello = {"hello": 1, "$db": "admin", "$clusterTime": clock(4)}
        self.assertEqual(target.body(wire.frame(11, hello, (), 0)), (11, 2013, hello))
