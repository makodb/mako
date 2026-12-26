"""Default-handler logs must not mask missing BSON, malformed records or changed files."""

from dataclasses import replace
import unittest

import bsoncodec
import log_output_target as target
from mongo80 import log_output as model
from mongo80.terms import Violation, check


LINE = b'MONGODB_LOG Debug command { "message": "Command started", "command": "{\\"ping\\":1}" }\n'


class DefaultOutput(unittest.TestCase):
    def test_frames(self):
        sample = {"ok": 1, "nested": LINE.decode()}
        doc = bsoncodec.encode(sample)
        values, lines = target.frames(doc + LINE + doc, 2)
        self.assertEqual(values, [sample, sample])
        self.assertEqual(lines, [{"level": "Debug", "component": "command",
                                  "entry": {"message": "Command started", "command": {"ping": 1}}}])
        for wrong in (LINE + doc, doc * 3, doc + LINE[:-1]):
            with self.assertRaises(ValueError):
                target.frames(wrong, 2)
        for malformed in (b'{"a":1,"a":2}', b'[]', b'{"reply":{}}', b'{"command":"[]", "command":"{}"}'):
            with self.assertRaises(ValueError):
                target.record(b"MONGODB_LOG Debug command " + malformed)

    def test_warning(self):
        warning = b"WARNING mongoc: Failed to open log file 'unavailable' with error: 'blocked'. Logging to stderr instead.\n"
        self.assertEqual(target.diagnostic(warning + LINE), (True, target.records(LINE)))
        self.assertEqual(target.diagnostic(LINE), (False, target.records(LINE)))
        for invalid in (warning.replace(b"unavailable", b"other"), warning + warning, warning[:-1], LINE[:-1]):
            with self.assertRaises(ValueError):
                target.diagnostic(invalid)

    def test_destination_and_filter(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 10)
        for plan in plans:
            ping, = (s for s in plan.steps if s.command)
            values = ping.expect.fields["logOutput"]
            self.assertEqual(values["warned"], plan.path == model.BLOCKED)
            self.assertEqual(sum(len(values[k]) for k in ("stdout", "stderr", "file")),
                             0 if model.FILTER in ping.rules else 2)
            if model.FILTER in ping.rules:
                with self.assertRaises(Violation):
                    check(values, {**values, "fileExists": True}, {})
            for changed in (replace(plan, path="../other"), replace(plan, level="trace"),
                            replace(plan, existing=1), replace(plan, steps=plan.steps[:-1])):
                with self.assertRaisesRegex(ValueError, "unregistered"):
                    target.capture(None, None, changed, {}, [], 1)
