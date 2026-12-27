"""Auxiliary process policies, actual child observations and deadline replay."""

import io
from unittest.mock import patch
import unittest

from mongo80 import auxiliary_process as model
from mongo80.terms import Unsupported, Violation, check
import automatic_target as target
import bsoncodec


class Process(unittest.TestCase):
    def test_default_conditions_and_shared_library(self):
        p = model.policy()
        self.assertEqual((p.selection_ms, p.connect_ms, p.try_once, p.cooldown), (10000, 10000, False, False))
        self.assertTrue(p.spawn and p.connect and not p.fail)
        for required in (True, False):
            with_library = model.policy(loaded=True, required=required)
            self.assertFalse(with_library.spawn or with_library.connect or with_library.fail)
        self.assertTrue(model.policy(required=True).fail)
        self.assertFalse(model.policy(required=True).connect)
        with self.assertRaises(Unsupported):
            model.policy(required=1)

    def test_disable_switches(self):
        for policy in (model.policy(automatic=False), model.policy(analyze=False)):
            self.assertFalse(policy.spawn or policy.connect)
        self.assertTrue(model.policy(bypass=True).connect)
        self.assertFalse(model.policy(bypass=True).spawn)

    def test_idle_arguments(self):
        self.assertEqual(model.arguments(()), [model.DEFAULT])
        self.assertEqual(model.arguments((model.IDLE + "X",)), [model.IDLE + "X", model.DEFAULT])
        for args in ((model.IDLE, "7"), ("--quiet", model.IDLE + "=3")):
            self.assertEqual(model.arguments(args), list(args))
        with self.assertRaises(Unsupported):
            model.arguments((model.IDLE, 17))
        step, = model.program("integer").steps
        self.assertTrue(step.expect.fields["invalidArgs"])
        self.assertEqual(step.review.expect.fields["children"][0]["args"][-1], "17")

    def test_process_receipts(self):
        row = {"args": [model.DEFAULT], "redirected": True}
        with patch.object(target.select, "select", return_value=([1], [], [])):
            self.assertEqual(target.receipts(io.BytesIO(bsoncodec.encode(row) * 2)), [row, row])
            self.assertEqual(target.receipts(io.BytesIO()), [])
            with self.assertRaises(Violation):
                target.receipts(io.BytesIO(b"x" * 4097))
        with patch.object(target.select, "select", return_value=([], [], [])):
            with self.assertRaises(Violation):
                target.receipts(io.BytesIO())

    def test_no_child_after_bypass_or_required_library_error(self):
        for mode in ("bypass-down", "bypass", "shared-required", "integer", "bypass-auto", "bypass-analysis"):
            self.assertEqual(model.expected(mode).fields["children"], [])
        down = model.expected("down")
        self.assertEqual(len(down.fields["children"]), 2)
        self.assertTrue(down.fields["selectionError"])
        self.assertFalse(down.fields["analysis"] or down.fields["events"] or down.fields["stored"])
        with self.assertRaises(Violation):
            check(down, {**down.fields, "connections": 5, "children": down.fields["children"][:1]}, {})

    def test_retry_observation(self):
        plan = model.program("retry")
        step, = plan.steps
        event, = step.expect.fields["events"]
        doc = {**event["command"].fields, "$db": "batches"}
        sample = {**step.expect.fields, "events": [{**event, "command": doc}], "retryNS": 500_000_000,
                  "libraryWarning": True, "schemaWarning": False}
        target.validate(step, sample, False)
        check(step.expect, sample, {})
        for update in ({"retryNS": 2_500_000_000}, {"withinBudget": False}, {"retryNS": False},
                       {"retryNS": None}, {"connections": 1}, {"children": [{"redirected": 1, "args": []}]}):
            with self.assertRaises(ValueError):
                target.validate(step, {**sample, **update}, False)
