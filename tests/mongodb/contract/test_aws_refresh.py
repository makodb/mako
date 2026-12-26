"""Environment refresh and endpoint-only cache transitions."""

import unittest

from mongo80 import aws_refresh as m
from mongo80.terms import Unsupported
import aws_refresh_target as target


class Refresh(unittest.TestCase):
    def test_source_order(self):
        lower = dict(file=True, role=True, task=True)
        self.assertEqual(m.begin(None, 0), "ec2")
        self.assertEqual(m.begin(None, 0, file=True, task=True), "ecs")
        self.assertEqual(m.begin(None, 0, **lower), "web-identity")
        self.assertEqual(m.begin(None, 0, key=True, **lower), "error")
        self.assertEqual(m.begin(None, 0, session=True, **lower), "error")
        self.assertEqual(m.begin(None, 0, key=True, secret=True, **lower), "environment")
        self.assertEqual(m.begin(None, 0, key=True, secret=True, custom=True, **lower), "custom")

    def test_strict_five_minute_window(self):
        for source in m.ENDPOINTS:
            loaded = m.complete(None, 100, source, authorized=True, expires=300101)
            self.assertEqual(loaded, m.Slot(source, 300101))
            self.assertEqual(m.begin(loaded, 100, key=True, secret=True), "cached")
            self.assertEqual(m.begin(loaded, 101, key=True, secret=True), "environment")
            self.assertEqual(m.begin(loaded, 102, key=True, secret=True), "environment")
            self.assertIsNone(m.complete(None, 100, source, authorized=True, expires=300100))
            self.assertIsNone(m.complete(None, 100, source, authorized=True))

    def test_misses_do_not_reserve_the_slot(self):
        cache = None
        left = m.begin(cache, 100, task=True)
        right = m.begin(cache, 101, file=True, role=True)
        self.assertEqual((left, right), ("ecs", "web-identity"))
        cache = m.complete(cache, 102, left, authorized=True, expires=900000)
        self.assertEqual(cache, m.Slot("ecs", 900000))
        cache = m.complete(cache, 103, right, authorized=True, expires=800000)
        self.assertEqual(cache, m.Slot("web-identity", 800000))
        self.assertIsNone(m.complete(cache, 104, "cached", authorized=False))

    def test_no_environment_cache(self):
        self.assertIsNone(m.complete(None, 1, "environment", authorized=True))
        with self.assertRaises(Unsupported):
            m.Slot("environment", 800000)
        with self.assertRaises(Unsupported):
            m.complete(None, 0, "environment", authorized=True, expires=900000)
        with self.assertRaises(Unsupported):
            m.begin(None, False)
        with self.assertRaises(Unsupported):
            m.begin(None, 0, key=1)

    def test_same_process_observations(self):
        for plan in m.histories():
            step, = plan.steps
            sample = step.expect.fields
            first, second = sample["sessions"]
            self.assertNotEqual(first["source"], second["source"])
            self.assertNotEqual(first["temporary"], second["temporary"])
            self.assertEqual(first["errorCode"] == 18, step.request["rotation"] == "denied")
            rows = [{"history": plan.name, "sample": sample}]
            self.assertEqual(target.summarize(rows, [plan], [(plan.name, 1, step)]), rows)
            with self.assertRaises(ValueError):
                target.summarize(rows, [plan], [])
            with self.assertRaises(ValueError):
                target.validate(step, {**sample, "sessions": [first, {**second, "errorCode": 18}]}, False)
