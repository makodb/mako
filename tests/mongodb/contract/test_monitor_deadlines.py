"""Check monitor socket identity, delay evidence and budget isolation."""

import struct
import unittest

import bsoncodec
import monitor_budget_target as target
from mongo80 import monitor_deadlines as model
from mongo80.terms import Unsupported, Violation, check


def message(body):
    data = bsoncodec.encode(body)
    return struct.pack("<iiiiIB", 21 + len(data), 5, 0, 2013, 0, 0) + data


def replies():
    return [["find", 3, 217, None], ["stream", 1, None, 460], ["rtt", 2, None, 460],
            ["stream", 1, None, None], ["rtt", 2, None, None]]


def sample(log):
    return {**target.summary("stream", ["stream", "rtt"], log), "read": "empty", "log": log,
            "invalid": False, "failed": 0}


class MonitorDeadlines(unittest.TestCase):
    def test_awaitable_and_rtt_use_different_connections(self):
        poll = message({"hello": 1})
        awaitable = message({"hello": 1, "topologyVersion": {}, "maxAwaitTimeMS": 500})
        self.assertEqual(target.classify(poll, "poll"), ("poll", None))
        self.assertEqual(target.classify(poll, "stream"), ("rtt", None))
        self.assertEqual(target.classify(awaitable, "stream"), ("stream", None))
        self.assertEqual(target.classify(message({"hello": 1, "maxTimeMS": 210}), "stream"), ("rtt", 210))
        with self.assertRaises(Violation):
            target.classify(message({"find": "outside", "$db": model.DB}), "stream")

    def test_require_same_socket_after_the_delayed_reply_and_distinct_observers(self):
        plan = model.history("both", True)
        step = plan.steps[0]
        check(step.expect, sample(replies()), {})
        for row, index, field in ((0, 2, None), (0, 2, 221), (0, 1, 2), (1, 2, 10), (2, 3, 215), (4, 1, 4)):
            log = replies()
            log[row][index] = field
            with self.assertRaises(Violation):
                check(step.expect, sample(log), {})
        with self.assertRaises(Violation):
            check(step.expect, sample(replies()[:-1]), {})

    def test_report_checks_delayed_frames_once_and_recomputes_observations(self):
        plan = model.history("both", True)
        row = {"history": plan.name, "sample": sample(replies())}
        passed = {(plan.name, 1, "find")}
        target.summarize([row], [plan], passed)
        for wrong in ({"failed": 1}, {"failed": False}, {"delays": [460, 461]}, {"log": replies()[1:]},
                      {"log": replies() + [["rtt", 2, None, 460]]}, {"log": replies() + [["poll", 2, None, None]]}):
            with self.assertRaises(ValueError):
                target.summarize([{**row, "sample": {**row["sample"], **wrong}}], [plan], passed)
        with self.assertRaises(Unsupported):
            model.history("both", 1)
        with self.assertRaises(ValueError):
            target.observe((1,), {**plan.steps[0].request, "delayMS": 10000})
