"""Observe C defaults on distinct unopened clients and reject malformed probes."""

from dataclasses import replace
import unittest

import driver
from mongo80 import discovery_defaults as model
from mongo80.terms import Long, Unsupported, Violation, check


class InitialSettings(unittest.TestCase):
    def test_effective_values(self):
        self.assertEqual(len(list(model.histories())), 33)
        for pooled, heartbeat in ((False, 60000), (True, 10000)):
            call = model.probe(pooled, {})
            settings = call.expect.fields["value"]
            self.assertEqual(call.request["initialSettings"], model.BASE)
            self.assertEqual(settings["tryOnce"], not pooled)
            self.assertEqual(settings["heartbeatMS"], Long(heartbeat))
            self.assertEqual(settings["minimumMS"], Long(500))
            self.assertEqual("socketMS" in settings, not pooled)
            for field in ("minimumMS", "heartbeatMS", "thresholdMS", "selectionMS"):
                with self.assertRaises(Violation):
                    check(settings, {**settings, field: int(settings[field])}, {})
            with self.assertRaises(Violation):
                check(settings, {**settings, "heartbeatMS": Long(500)}, {})

    def test_explicit_zero_and_uri_bounds(self):
        for key, value in (("serverSelectionTimeoutMS", "selectionMS"), ("localThresholdMS", "thresholdMS"),
                           ("socketCheckIntervalMS", "socketMS"), ("connectTimeoutMS", "connectMS")):
            zero = model.probe(False, {key: 0})
            self.assertEqual(zero.request["initialSettings"], model.BASE + "?" + key + "=0")
            self.assertEqual(zero.expect.fields["value"][value] == Long(0), key == "localThresholdMS")
        plans = [p.steps[1] for p in model.histories() if "-period-" in p.name]
        self.assertEqual([s.expect.fields["value"] for s in plans], [False, False, False, True, True])

    def test_registration(self):
        with self.assertRaises(Unsupported):
            model.probe(True, {"socketCheckIntervalMS": 147})
        with self.assertRaises(Unsupported):
            model.probe(False, {"serverSelectionTryOnce": 1})
        p = next(model.histories())
        one = p.steps[1]
        changed = replace(one, request={**one.request, "initialSettings": model.BASE + "?unsupported=1"})
        with self.assertRaisesRegex(ValueError, "unregistered"):
            driver.invoke_library(None, replace(p, steps=(p.steps[0], changed, p.steps[-1])))
