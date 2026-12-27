"""Counterexamples for the load balanced cursor and connection predicates."""

from dataclasses import replace
import unittest

import driver
from mongo80 import balanced_cursors as model
from mongo80.terms import Long, ObjectId, Violation, check
from test_apm import sample


class BalancedCursorTests(unittest.TestCase):
    def test_getmore_reuses_the_find_operation_and_connection(self):
        plan = model.program("drain", 3, None)
        more, = [s for s in plan.steps if s.command == "getMore"]
        coll = next(s.request["collection"] for s in plan.steps if s.request.get("keepCursor"))
        service = ObjectId(bytes(range(12)))
        env = {"server": Long(1), "connection": Long(10), model.SERVICE.name: service, "cursor": Long(51),
               "operation1": Long(91)}
        args = {"command_name": "getMore", "database_name": "contract", "service_id": service}
        command = {"collection": coll, "getMore": Long(51), "batchSize": Long(2)}
        response = {"ok": 1.0, "cursor": {"id": Long(0), "ns": "contract." + coll, "nextBatch": [{"_id": 2}]}}
        a = sample("started", command=command, **args)
        b = sample("succeeded", reply=response, **args)
        expected = more.expect.fields["callbacks"]
        check(expected, [a, b], env.copy())
        for change in ({"server_connection_id_int64": Long(11)}, {"service_id": ObjectId(bytes(12))},
                       {"operation_id": Long(92)}, {"server_id": Long(2)}, {"service_id": None}):
            with self.assertRaises(Violation):
                check(expected, [sample("started", command=command, **{**args, **change}), b], env.copy())
        for bad in ({"getMore": Long(52)}, {"batchSize": 1}, {"sort": {"_id": 1}}):
            with self.assertRaises(Violation):
                check(expected, [sample("started", command={**command, **bad}, **args), b], env.copy())
        for bad in ({"id": Long(51)}, {"nextBatch": []}, {"ns": "other"}):
            with self.assertRaises(Violation):
                altered = {**response, "cursor": {**response["cursor"], **bad}}
                check(expected, [a, sample("succeeded", reply=altered, **args)], env.copy())

    def test_handle_lifetime_and_early_close(self):
        for plan, (_, count, stop) in zip(model.histories(), model.CASES, strict=True):
            commands = [s.command for s in plan.steps if s.command]
            n = (count if stop is None else stop) - 1
            expected = ["insert", "hello", "find"] + ["getMore"] * (n // 2)
            if stop:
                expected.append("killCursors")
            self.assertEqual(commands, expected + ["find"])
            for s in plan.steps:
                if model.SILENT in s.rules:
                    self.assertTrue(s.request["observeApm"])
                    self.assertEqual(s.expect.fields["callbacks"], [])
                    self.assertEqual(s.expect.fields["events"], [])
            close, = [s for s in plan.steps if s.request["api"] == "mongoc_cursor_destroy"]
            self.assertEqual(model.CLOSE in close.rules, bool(stop))
            if not stop:
                continue
            post = close.expect.fields["callbacks"][1]["calls"]["mongoc_apm_command_succeeded_get_reply"]
            ok = {"ok": 1.0, "cursorsKilled": [Long(42)], "cursorsAlive": [],
                  "cursorsNotFound": [], "cursorsUnknown": []}
            check(post, ok, {"cursor": Long(42)})
            for bad in ({"cursorsKilled": [Long(43)]}, {"cursorsAlive": [Long(42)]},
                        {"cursorsNotFound": [Long(42)]}, {"ok": 0}):
                with self.assertRaises(Violation):
                    check(post, {**ok, **bad}, {"cursor": Long(42)})
            subset = tuple(s for s in plan.steps if s is not close)
            with self.assertRaises(ValueError):
                driver.connection_string(32221, replace(plan, steps=subset), None)

    def test_unknown_window_rejected(self):
        with self.assertRaises(ValueError):
            model.program("drain", 2, 0)
