from copy import deepcopy
from dataclasses import replace
import unittest

import driver
import sources
from mongo80 import generic_commands as model, replica, server_faults, server_routers
from mongo80.terms import Binary, Long, Violation, check


def program(name):
    return next(p for p in model.histories() if p.name == "generic_" + name)


class GenericCommandTest(unittest.TestCase):
    def test_published_case_index(self):
        rows = sources.rows("generic_commands")
        self.assertEqual([r["history"] for r in rows],
                         [*("generic_command_" + name for name in model.COMMANDS),
                          *("generic_cursor_" + name for name in model.CURSORS)])
        self.assertEqual([r["index"] for r in rows], list(range(11)) + list(range(10)))
        self.assertEqual({r["profile"] for r in rows}, {"single", "replicaset", "sharded", "load-balanced"})
        self.assertEqual(len({r["sha256"] for r in rows}), len(rows))
        self.assertTrue(all(0 < r["first"] < r["last"] for r in rows))
        self.assertEqual(len(model.histories()), 30)

    def test_private_placement(self):
        self.assertEqual(program("cursor_metadata").profile, server_routers.PROFILE)
        for name in ("close", "exhaust"):
            self.assertEqual(program("cursor_" + name).profile, replica.BALANCED)
        plan = program("command_nearest")
        self.assertEqual(plan.profile, server_faults.PROFILE)
        uri = driver.connection_string(37010, plan, None)
        self.assertIn("retryWrites=true&retryReads=true", uri)
        self.assertIn("replicaSet=" + replica.SET_NAME, uri)
        for port in (True, "37010", 65536):
            with self.assertRaises(ValueError):
                driver.connection_string(port, plan, None)
        other = deepcopy(plan)
        other.steps[0].request["command"]["ping"] = 2
        with self.assertRaises(ValueError):
            driver.connection_string(37010, other, None)
        with self.assertRaises(ValueError):
            driver.connection_string(37010, replace(plan, profile=replica.BALANCED), None)

    def test_default_fields_and_input_bytes(self):
        session = {"id": Binary(bytes.fromhex("0123456789ab4def8123456789abcdef"), 4)}
        body = {"ping": 1, "$db": "db", "lsid": session}
        result = {"events": [{"name": "ping", "database": "db", "command": body}],
                  "explicit": session, "unchanged": True, "replies": [{"ok": 1.0}], "success": True}
        expect = program("command_explicit").steps[0].expect
        check(expect, result, {})
        for field in ("txnNumber", "readConcern", "writeConcern", "$readPreference"):
            body[field] = Long(1)
            with self.assertRaises(Violation):
                check(expect, result, {})
            del body[field]
        with self.assertRaises(Violation):
            check(expect, {**result, "unchanged": False}, {})
        with self.assertRaises(Violation):
            check(expect, {**result, "explicit": {"id": Binary(bytes.fromhex("ff23456789ab4def8123456789abcdef"), 4)}}, {})

    def test_lifetime_and_server_continuity(self):
        expect = program("cursor_implicit").steps[0].expect
        attrs = {"server": True, "session": True, "db": "db"}
        find = {**attrs, "name": "find", "command": {"find": "collection", "batchSize": 2, "$db": "db"}}
        more = {**attrs, "name": "getMore", "link": True, "command": {"collection": "collection", "$db": "db"}}
        result = {"unchanged": True, "result": "ok", "rows": model.ROWS, "events": [find, more],
                  "ended": [False, False, True, True, True], "closed": True, "sessionEnded": True,
                  "batches": [{"namespace": "db.collection", "exhausted": False, "size": 2},
                              {"namespace": "db.collection", "exhausted": True, "size": 3}]}
        check(expect, result, {})
        for field in ("server", "session", "link"):
            with self.assertRaises(Violation):
                check(expect, {**result, "events": [find, {**more, field: False}]}, {})
        with self.assertRaises(Violation):
            check(expect, {**result, "ended": [False] * 5}, {})
        with self.assertRaises(Violation):
            check(expect, {**result, "events": [find, more, more]}, {})

    def test_only_time_case_ignores_later_events(self):
        plans = [p for p in model.cursors() if "initialPair" in p.steps[0].expect.fields]
        self.assertEqual(plans, [program("cursor_time")])
        step = plans[0].steps[0]
        self.assertNotIn("result", step.expect.fields)
        before, after = step.expect.fields["initialPair"]
        self.assertEqual(before.fields["command"].fields["maxTimeMS"], 200)
        self.assertEqual(after.fields["command"].fields["maxTimeMS"], 300)

    def test_late_getmore_changes_only(self):
        step = program("cursor_mutable").steps[0]
        initial, first, second = (x.fields["command"].fields for x in step.expect.fields["events"])
        self.assertNotIn("comment", initial)
        self.assertEqual([(e["comment"], e["batchSize"]) for e in (first, second)],
                         [("first", 2), ("second", 5)])
        self.assertNotIn("comment", step.request["command"])

    def test_different_preference_forms_same_prediction(self):
        obj = program("cursor_nearest").steps[0]
        string = program("cursor_nearest_string").steps[0]
        self.assertTrue(obj.request["preferenceObject"])
        self.assertFalse(string.request["preferenceObject"])
        self.assertEqual(obj.expect, string.expect)
