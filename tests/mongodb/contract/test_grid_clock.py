"""Prove the time and metadata checks reject the wrong edge of a successful upload."""

from dataclasses import replace
import unittest

from mongo80 import grid_clock as model
from mongo80.client import ComparedCall
from mongo80.terms import Millis, Violation, check


class GridClock(unittest.TestCase):
    def test_clock(self):
        plan = model.program(0, 0)
        opened, closed = (s.expect.fields for s in plan.steps if model.TIME in s.rules)
        row = closed["events"][-1]["command"].fields["documents"][0]
        read, = (s.expect.fields["rows"][0] for s in plan.steps if model.SAVED in s.rules)
        bounds = [opened["openedAt"], closed["closeStartedAt"], row.fields["uploadDate"],
                  closed["closeFinishedAt"], read.fields["uploadDate"]]
        for ok in ([1, 2, 2, 2, 2], [1, 2, 3, 4, 3]):
            check(bounds, list(map(Millis, ok)), {})
        for bad in ([1, 1, 1, 1, 1], [2, 1, 3, 4, 3], [1, 2, 1, 4, 1],
                    [1, 2, 5, 4, 5], [1, 2, 3, 4, 4]):
            env = {}
            with self.assertRaises(Violation):
                check(bounds, list(map(Millis, bad)), env)
            self.assertEqual(env, {})

    def test_matrix(self):
        programs = model.histories()
        self.assertEqual(len(programs), 12)
        for p in programs:
            self.assertTrue(model.registered(p))
            opened, closed = [s for s in p.steps if model.OPTION in s.request]
            self.assertEqual(closed.request["api"], "mongoc_stream_close")
            after = p.steps[p.steps.index(closed) + 2]
            self.assertIn("client.grid_close_write", after.rules)
            self.assertFalse(after.expect.fields["success"])
            self.assertEqual(after.expect.fields["events"], [])
            self.assertFalse(model.registered(replace(p, steps=tuple(s for s in p.steps if s != opened))))
            self.assertEqual(isinstance(p.steps[-1], ComparedCall), p.name.endswith("_0"))

    def test_presence(self):
        final = model.program(0, 0).steps[-1]
        first = final.expect.fields["rows"][0]
        second = final.review.expect.fields["rows"][0]
        values = {**first.fields, "uploadDate": Millis(1)}
        check(first, values, {})
        check(second, {**values, "metadata": {}}, {})
        with self.assertRaises(Violation):
            check(second, values, {})
        for metadata in ({}, None, {"x": 1}):
            with self.assertRaises(Violation):
                check(first, {**values, "metadata": metadata}, {})
        with self.assertRaises(Violation):
            check(second, {**values, "metadata": {"x": 1}}, {})
