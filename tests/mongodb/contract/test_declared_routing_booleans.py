"""Keep each migration spelling isolated and DDL postconditions guarded."""

import unittest
from collections import Counter

from mongo80 import declared_routing_booleans as cases
from mongo80.terms import Undefined


class RoutingBooleans(unittest.TestCase):
    def test_spelling_and_value_are_isolated(self):
        plans = list(cases.histories(driver=False))
        clients = list(cases.histories(driver=True))
        counts = Counter()
        self.assertEqual(len(plans), 4)
        for plan, client in zip(plans, clients, strict=True):
            self.assertEqual(client.name, "driver-" + plan.name)
            for i, bad in enumerate(plan.steps):
                if not {cases.KEY, cases.MOVE}.intersection(bad.rules):
                    continue
                valid = next(s for s in plan.steps[i + 1:] if s.command == bad.command and
                             {cases.KEY, cases.MOVE}.isdisjoint(s.rules))
                self.assertEqual(valid.request.keys(), bad.request.keys())
                path, = [k for k in bad.request if valid.request[k] != bad.request[k]]
                self.assertIs(type(valid.request[path]), bool)
                self.assertIn(bad.request[path], (None, Undefined(), "abc"))
                counts[bad.command, path] += 1
                self.assertTrue(cases.independent(plan, i + 1))
                self.assertIn(plan.steps[i + 1].command, ("find", "listCollections"))
            rejected = [c for c in client.steps if c.expect.fields["success"] is False]
            self.assertEqual(len(rejected), 9 if plan.name.endswith("_keys")
                             else 3 if plan.name.endswith("_range") else 6)
        expected = {"moveChunk": ("waitForDelete", "_waitForDelete", "secondaryThrottle", "_secondaryThrottle"),
                    "moveRange": ("secondaryThrottle",), "shardCollection": (cases.IMPLICIT, cases.ENFORCE),
                    cases.keys.REFINE: (cases.ENFORCE,)}
        self.assertEqual(counts, {(k, f): 3 for k, fields in expected.items() for f in fields})
