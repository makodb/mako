import json
import unittest

import contract
from mongo80.logging import Logging
from mongo80.terms import LogEntries, Ref, Unsupported, Violation, check


class LogTests(unittest.TestCase):
    def test_structured_log_buffer_is_bounded_and_rejects_malformed_records(self):
        record = {"t": {"$date": "2025-01-30T03:04:05Z"}, "c": "COMMAND", "s": "D1",
                  "ctx": "conn1", "id": 123, "msg": "sensitive marker"}
        line = json.dumps(record)
        expected = LogEntries(Ref("size"))
        check(expected, [], {"size": 0})
        check(expected, [line] * 1024, {"size": 1234})
        for bad in ([line] * 1025, [line], [json.dumps({**record, "s": "D8"})] * 1024, [False] * 1024):
            with self.assertRaises(Violation) as exc:
                check(expected, bad, {"size": 1234})
            self.assertNotIn("sensitive marker", str(exc.exception))
        for malformed in (line[:-2], json.dumps({**record, "id": True}), "invalid", "[]"):
            with self.assertRaises(Violation):
                check(expected, [malformed], {"size": 1})

    def test_nested_inheritance_does_not_erase_other_levels(self):
        log = Logging("test")
        log.configure({"verbosity": 1, "query": {"verbosity": 3},
                       "storage": {"verbosity": 4, "journal": 1}})
        log.components()
        original = log.m.steps[-1].expect.fields["logComponentVerbosity"].fields
        log.configure({"storage": {"journal": -1}})
        self.assertEqual(log.levels["storage.journal"], -1)
        self.assertEqual(log.levels["storage"], 4)
        self.assertEqual(log.levels["query"], 3)
        self.assertEqual(log.values["logLevel"], 1)
        with self.assertRaises(Violation):
            check(original["storage"].fields["journal"], {"verbosity": -1}, {})
        for change in ({"verbosity": -1}, {"command": 6}, {"query": False}, {"other": 5}):
            with self.assertRaises(Unsupported):
                log.configure(change)
