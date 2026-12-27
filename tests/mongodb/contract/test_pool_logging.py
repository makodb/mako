"""Connection log projection, value checks, and independent report replay."""

import json
import logging
import unittest

from mongo80 import pool_logging as model
from mongo80.terms import Unsupported, Violation, check
import pool_logging_target as target


def row(name, index=None, **fields):
    result = {"message": "Connection " + name, "debug": True, "endpoint": True, **fields}
    if index is not None:
        result["driverConnectionId"] = index
    return result


def initial(**options):
    return [row("pool created", **options), row("pool ready"), row("checkout started"),
            row("created", 1), row("ready", 1, durationMS=4.8), row("checked out", 1, durationMS=7)]


class PoolLogs(unittest.TestCase):
    def test_creation_requires_all_explicit_zeroes(self):
        for mode in model.MODES:
            if not mode.startswith("zero"):
                continue
            step = model.history(mode).steps[0]
            options = step.request["options"]
            start = step.expect.fields["messages"][0]
            check(start, row("pool created", **options), {})
            for key in options:
                missing = dict(options)
                del missing[key]
                with self.assertRaises(Violation):
                    check(start, row("pool created", **missing), {})

    def test_actual_connection_component_and_address(self):
        capture = target.Capture(27020)
        record = logging.LogRecord("pymongo.connection", logging.DEBUG, "", 1, "", (), None)
        record.msg = json.dumps({"message": "Connection created", "driverConnectionId": 1,
                                 "serverHost": "127.0.0.1", "serverPort": 27020})
        capture.emit(record)
        self.assertEqual(capture.rows, [row("created", 1)])
        record.levelno = logging.INFO
        record.name = "pymongo.other"
        capture.port = 27019
        capture.emit(record)
        self.assertEqual(capture.rows[1], row("created", 1, debug=False, endpoint=False))
        capture.close()

    def test_match_a_wait_duration_in_milliseconds(self):
        plan = model.history("timeout")
        messages = [*initial(maxPoolSize=1, waitQueueTimeoutMS=175), row("checkout started"),
                    row("checkout failed", reason=model.TIMEOUT, durationMS=179.2), row("checked in", 1),
                    row("checkout started"), row("checked out", 1, durationMS=1), row("checked in", 1),
                    row("closed", 1, reason=model.POOL), row("pool closed")]
        sample = {"outcomes": ["ok", "timeout"], "commands": ["find", "endSessions"],
                  "messages": messages, "faults": 0}
        target.summarize([{"history": plan.name, "sample": sample}], [plan], [(plan.name, 1, "find")], [])
        for index, diff in ((0, {"serviceId": "other"}), (1, {"debug": False}), (2, {"endpoint": False}),
                            (7, {"durationMS": 0.1792}), (8, {"driverConnectionId": 2}), (9, {"message": "other"})):
            wrong = messages.copy()
            wrong[index] = {**wrong[index], **diff}
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, {**sample, "messages": wrong}, {})

    def test_reason_wording_is_separate_from_clear_and_close(self):
        plan = model.history("stale")
        messages = [*initial(), row("pool cleared"), row("checked in", 1),
                    row("closed", 1, reason="a different stale reason"), row("pool closed")]
        sample = {"outcomes": ["shutdown"], "commands": ["find"], "messages": messages, "faults": 1}
        rows = [{"history": plan.name, "sample": sample}]
        compared = [{"history": plan.name, "matched": True}]
        target.summarize(rows, [plan], [], compared)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], [])
        messages[8]["reason"] = model.STALE
        check(plan.steps[0].expect, sample, {})
        del messages[6]
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], compared)

    def test_controls_and_invalid_schedule(self):
        with self.assertRaises(Unsupported):
            model.history("custom")
        with self.assertRaises(ValueError):
            target.observe((27017,), {"mode": "default"})
        with self.assertRaises(ValueError):
            target.summarize([], [model.history("info")], [], [])
