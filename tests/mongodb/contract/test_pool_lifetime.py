"""Creation waves, in-use connections and event order at client shutdown."""

import sys
import threading
import unittest

import lifetime_target as target
from mongo80 import pool_lifetime as model
from mongo80.terms import Unsupported, Violation, check


def timeline():
    result = [["start", 0, i] for i in range(5)]
    result.extend([["created", 1, 0], ["created", 2, 1]])
    for i in range(5):
        if i >= 2:
            result.append(["created", i + 1, i])
        result.extend([["ready", i + 1, i], ["out", i + 1, i]])
    result.extend([["in", i + 1, i] for i in range(1, 5)])
    result.extend([["closed", i + 1, -1] for i in range(1, 5)])
    result.extend([["socket", i + 1, -1] for i in range(1, 5)])
    result.extend([["pool", 0, -1], ["in", 1, 0], ["closed", 1, 0], ["socket", 1, 0]])
    return result


def sample(events):
    return {"allReady": True, "addresses": True, "reasons": True, "results": ["empty"] * 5,
            "events": events, "rejected": True, **target.derive(events)}


class PoolLifetime(unittest.TestCase):
    def test_pending_limit_is_measured_between_creation_and_ready(self):
        schedule = timeline()
        first = sample(schedule)
        step = model.history("default").steps[0]
        self.assertNotIn("maxConnecting", step.request["options"])
        check(step.expect, first, {})
        self.assertEqual((first["peak"], first["firstWave"]), (2, 2))
        schedule.insert(7, schedule.pop(11))
        self.assertEqual(schedule[7], ["created", 3, 2])
        with self.assertRaises(Violation):
            check(step.expect, sample(schedule), {})
        check(model.history("triple").steps[0].expect, sample(schedule), {})

    def test_closing_before_checkin_or_after_teardown(self):
        trial = model.history("socket_one").steps[0]
        data = timeline()
        target.validate(trial, sample(data), False)
        check(trial.expect, sample(data), {})
        self.assertEqual(sample(data)["idleBeforeClose"], 4)
        for i, j in ((-1, -2), (-3, -2)):
            changed = list(data)
            changed[i], changed[j] = changed[j], changed[i]
            with self.assertRaises(Violation):
                check(trial.expect, sample(changed), {})
        check(model.history("one").steps[0].expect, sample(data[:-2] + data[-2:][::-1]), {})
        for missing in ("socket", "in", "closed"):
            with self.assertRaises(Violation):
                check(trial.expect, sample([e for e in data if e[0] != missing]), {})

    def test_replay_recomputes_counts_and_rejects_another_occupancy(self):
        plan = model.history("one")
        good = {"history": plan.name, "sample": sample(timeline())}
        target.summarize([good], [plan], {(plan.name, 1, "find")})
        for change in ({"heldAfterClose": 2}, {"peak": True}, {"events": [["created", -1, 0]]},
                       {"events": []}, {"closedOnce": 1}):
            with self.assertRaises(ValueError):
                target.validate(plan.steps[0], {**good["sample"], **change}, False)
        with self.assertRaises(Unsupported):
            model.history("unbounded")
        with self.assertRaises(ValueError):
            target.observe((1,), {**plan.steps[0].request, "held": 8})

    def test_disposal_tracing_restores_thread_state_even_on_failure(self):
        previous = sys.getprofile()
        with self.assertRaisesRegex(RuntimeError, "stop"):
            with target.teardown(True, ("127.0.0.1", 1), threading.local(), threading.Condition(), {}, []):
                self.assertIsNot(sys.getprofile(), previous)
                raise RuntimeError("stop")
        self.assertIs(sys.getprofile(), previous)
