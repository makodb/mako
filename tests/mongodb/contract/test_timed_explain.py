from dataclasses import replace
import unittest

import contract
from mongo80 import explain, stable_client
from mongo80.terms import Violation, check


class TimedExplain(unittest.TestCase):
    def test_only_the_outer_command_carries_the_limit(self):
        plan, = stable_client.ordinary([explain.timed()])
        setup, *calls = plan.steps
        self.assertEqual(setup.request["command"], {"create": "collection"})
        self.assertEqual(len({s.request["api"] for s in calls}), 6)
        self.assertEqual(sum("opts" in s.request for s in calls), 3)
        inner = {"find": "collection", "filter": {"name": "john doe"}}
        for call in calls:
            req = call.request
            self.assertEqual(req["command"]["explain"], inner)
            self.assertEqual(req.get("opts", req["command"])["maxTimeMS"], 2000)
            event, = call.expect.fields["events"]
            self.assertEqual(event["database"], "explain-test")
            good = {"explain": inner, "maxTimeMS": 2000}
            check(event["command"], good, {})
            for bad in ({"explain": inner}, {**good, "maxTimeMS": 2001},
                        {**good, "explain": {**inner, "maxTimeMS": 2000}}):
                with self.assertRaises(Violation):
                    check(event["command"], bad, {})
        with self.assertRaisesRegex(ValueError, "invalid timed explain"):
            contract.validate([replace(plan, steps=plan.steps[1:])], contract.rulebook(), "client")
