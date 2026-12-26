"""CMAP schedule extraction, isolation and independent comparison tests."""

import copy
from dataclasses import replace
import json
import unittest

import cmap_target as target
from mongo80 import cmap_scripts as model
from mongo80.terms import Unsupported, Violation, check
import published_cmap
import run
import sources


class PublishedCMAP(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("cmap_scripts")
        cls.plans = {p.name: p for p in model.histories(cls.rows)}

    def test_source_shape_and_gates(self):
        self.assertEqual(len(self.plans), 33)
        docs = {row["source"]: json.dumps({"version": 1, **{k: v for k, v in row.items() if k != "source"}})
                for row in self.rows}
        self.assertEqual(published_cmap.rows(docs), self.rows)
        for edit in ({"version": 2}, {"runOn": [{"minServerVersion": "9.0.0"}]}, {"extra": []}):
            name = next(iter(docs))
            with self.assertRaises(ValueError):
                published_cmap.rows({**docs, name: json.dumps({**json.loads(docs[name]), **edit})})
        docs.pop(name)
        with self.assertRaises(ValueError):
            published_cmap.rows(docs)

    def test_workers_connections_and_mandatory_inputs(self):
        valid = [{"name": "start", "target": "one"}, {"name": "checkOut", "thread": "one", "label": "c"},
                 {"name": "waitForThread", "target": "one"}, {"name": "checkIn", "connection": "c"}]
        self.assertEqual(model.schedule(valid), ["main", "one", "main", "main"])
        for bad in (valid[1:], valid + valid[1:2], valid + valid[-1:], valid + valid[:1],
                    [{"name": "checkOut", "other": 1}], [{"name": "clear", "thread": "unknown"}]):
            with self.assertRaises(Unsupported):
                model.schedule(bad)
        with self.assertRaises(Unsupported):
            model.history({**self.rows[0], "poolOptions": {"backgroundThreadIntervalMS": 0}})
        with self.assertRaises(ValueError):
            target.observe((1,), {"case": "create"})

    def test_only_unmodified_unit_cases_can_share_a_server(self):
        plans = list(self.plans.values())
        groups = [g for _, g in run.deployments(plans)]
        self.assertEqual(sorted(map(len, groups)), [1] * 7 + [26])
        for group in groups:
            self.assertTrue(all(p.steps[0].request["integration"] == (len(group) == 1) for p in group))
        fake = copy.deepcopy(plans[0])
        fake.steps[0].request["options"]["maxPoolSize"] = 77
        for group in ([fake], [plans[0]] * 2, [replace(plans[0], name="cmap_unknown")]):
            with self.assertRaises(ValueError):
                list(run.deployments(group))

    def test_prefix_after_ignore_and_typed_wildcard(self):
        plan = self.plans["cmap_checkin"]
        step = plan.steps[0]
        seen = [{"type": "ConnectionReady", "connectionId": 2},
                {"type": "ConnectionCheckedIn", "connectionId": 2},
                {"type": "ConnectionCheckedIn", "connectionId": 3}]
        records = [{**e, "address": "127.0.0.1:27288"} for e in seen]
        prefix = target.projection(records, step.request)
        self.assertEqual(prefix, records[1:2])
        check(step.expect.fields["events"], prefix, {})
        for value in (None, True, 0):
            with self.assertRaises(Violation):
                check(step.expect.fields["events"], [{**prefix[0], "connectionId": value}], {})

    def test_clear_order_and_published_verdict_replay(self):
        plan = self.plans["cmap_create_min_size_error"]
        records = [{"type": "ConnectionPoolReady"}, {"type": "ConnectionCreated"},
                   {"type": "ConnectionClosed", "connectionId": 1, "reason": "error"},
                   {"type": "ConnectionPoolCleared"}]
        events = [{**e, "address": "127.0.0.1:27288"} for e in records]
        sample = {"addresses": True, "lanes": ["main"] * 3, "scheduled": True,
                  "faults": 1, "error": None, "maintenance": ["NotPrimaryError"], "records": events, "events": events}
        secondary = [{"history": plan.name, "matched": True}]

        def replay(value, comparisons=secondary):
            target.summarize([{"history": plan.name, "sample": value}], [plan], [], comparisons)

        replay(sample)
        with self.assertRaises(ValueError):
            replay(sample, [])
        for diff in ({"faults": 0}, {"maintenance": []}, {"events": events[:2]}, {"lanes": ["main"]},
                     {"events": events[:-1], "records": events[:-1]}, {"scheduled": False}):
            with self.assertRaises(ValueError):
                replay({**sample, **diff})
        events[2], events[3] = events[3], events[2]
        check(plan.steps[0].expect, sample, {})
        with self.assertRaises(Violation):
            check(plan.steps[0].review.expect, sample, {})

    def test_error_type_and_message(self):
        step = self.plans["cmap_wait_queue_timeout"].steps[0]
        error = {"type": "WaitQueueTimeoutError", "message": "includes driver-specific pool fields"}
        check(step.review.expect.fields["error"], error, {})
        with self.assertRaises(Violation):
            check(step.expect.fields["error"], error, {})
        with self.assertRaises(Violation):
            check(step.review.expect.fields["error"], {"type": "PoolClosedError"}, {})
