from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import grid_rejection as model, gridfs
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def selected(plan, key):
    return [s for s in plan.steps if "client.grid_" + key in s.rules]


class ServerRejectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix(model.PREFIX): p for p in model.histories()}

    def test_exact_prefix_before_application_cleanup(self):
        self.assertEqual(len(self.plans), 13)
        for name, plan in self.plans.items():
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            _, length, point = name.split("_")
            file = model.grid_partial.sample(int(length))
            count = len(file.chunks()) if point == "files" else int(point)
            on, off = selected(plan, "validator")
            field = {"filename": {"$ne": file.filename}} if point == "files" else {"n": {"$ne": count}}
            self.assertEqual(on.request["command"]["validator"], field)
            self.assertEqual(off.request["command"]["validator"], {})
            query, = selected(plan, "orphans")
            cleanup, = selected(plan, "orphan_cleanup")
            first, inspect, reset, purge = map(plan.steps.index, (on, query, off, cleanup))
            self.assertTrue(first < inspect < reset < purge)
            events = [e["name"] for s in plan.steps[first+1:inspect] for e in s.expect.fields["events"]]
            self.assertEqual(events, ["insert"] * (count + 1) + ["find"])
            self.assertEqual(query.request["filter"], {"files_id": {"$eq": file.id}})
            self.assertEqual(query.request["filter"], cleanup.request["filter"])
            self.assertEqual(query.request["opts"], {"sort": {"n": 1}})
            env = {f"chunk{i}": gridfs.oid(i + 8) for i in range(count)}
            rows = [{"_id": env[f"chunk{i}"], **p} for i, p in enumerate(file.chunks()[:count])]
            pattern = query.expect.fields["rows"]
            check(pattern, rows, env)
            extra = {"_id": gridfs.oid(28), "files_id": file.id, "data": Binary(b"x"), "n": count}
            for wrong in [[*rows, extra], *([rows[1:], [{**rows[0], "_id": extra["_id"]}, *rows[1:]],
                                            [{**rows[0], "data": Binary(b"")}, *rows[1:]]] if count else [])]:
                with self.assertRaises(Violation):
                    check(pattern, wrong, env)
            check(cleanup.expect.fields["reply"], {"deletedCount": count}, {})
            with self.assertRaises(Violation):
                check(cleanup.expect.fields["reply"], {"deletedCount": count + 1}, {})

    def test_stream_status_persists_after_close_and_repeated_write(self):
        issue = {"code": Long(121), "server": True, "streamSocket": False, "writeConcern": False,
                 "message": "invalid document"}
        for name, p in self.plans.items():
            if name.startswith("copy"):
                call, = selected(p, "server_copy")
                self.assertFalse(call.expect.fields["success"])
                self.assertIn("id", call.expect.absent)
                check(call.expect.fields["error"], issue, {})
                continue
            during = name.startswith("direct_513_")
            self.assertEqual(len(selected(p, "server_status")), 3 if during else 2)
            for step in selected(p, "server_status"):
                fields = {"success": True, "hasError": True, "events": []}
                check(step.expect, {**fields, "error": issue}, {})
                for invalid in ({"server": False}, {"code": Long(11000)}, {"message": ""}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**fields, "error": {**issue, **invalid}}, {})
            close, = selected(p, "server_close")
            self.assertEqual(bool(close.expect.fields["events"]), not during)
            self.assertEqual(close.expect.fields["status"], 1)
            again = selected(p, "server_write")[-1]
            check(again.expect, {"success": False, "events": [], "count": Long(-1)}, {})

    def test_peer_stops_exactly_at_validation_failure(self):
        for case in model.CASES:
            plan, replies = case.compile()
            events = [e for s in plan.steps for e in s.expect.fields["events"]]
            self.assertEqual(len(events), len(replies))
            if case.release:
                self.assertEqual(replies[-1], {"ok": 1.0, "n": case.index})
                deletion = events.pop()
                self.assertEqual(deletion["name"], "delete")
                item, = deletion["command"].fields["deletes"]
                check(item, {"q": {"files_id": {"$eq": gridfs.oid(77)}}, "limit": 0}, {})
                with self.assertRaises(Violation):
                    check(item, {"q": {}, "limit": 0}, {})
                replies = replies[:-1]
            self.assertEqual([e["name"] for e in events], ["find"] + ["insert"] * (case.index + 1))
            self.assertEqual(replies[-1]["writeErrors"][0]["code"], 121)
            for i, event in enumerate(events[1:]):
                row, = event["command"].fields["documents"]
                self.assertEqual(row.fields["n"], i)
                self.assertEqual(row.fields["_id"].name, f"chunk{i}")
            self.assertEqual(len(row.fields["data"].data), 1 if case.index == 4 else 128)
        with self.assertRaises(Unsupported):
            model.Case(5)
        with self.assertRaises(Unsupported):
            model.program(513, 1, caller=True)
        plan = self.plans["direct_513_1"]
        bad = replace(plan, steps=tuple(s for s in plan.steps if "client.grid_orphans" not in s.rules))
        with self.assertRaisesRegex(ValueError, "GridFS server rejection"):
            contract.validate([bad], contract.rulebook(), "client")
