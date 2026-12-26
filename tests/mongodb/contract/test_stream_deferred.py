"""A failed watch is a handle with a durable server error, even after next."""

from collections import Counter
from dataclasses import replace
import unittest

from mongo80 import stream_deferred as model
from mongo80.terms import Unsupported, Violation, check


class DeferredStream(unittest.TestCase):
    def test_inherited_and_explicit_levels(self):
        counts = Counter()
        for plan in model.histories():
            self.assertTrue(model.registered(plan))
            call, = (s for s in plan.steps if s.command == "aggregate")
            event, = call.expect.fields["events"]
            cmd = event["command"].fields
            self.assertTrue(call.expect.fields["success"])
            self.assertEqual(call.request["pipeline"], [])
            opts = call.request["opts"]
            if model.SETTING in call.request:
                expected = opts.get("readConcern", {"level": call.request[model.SETTING]})
                self.assertEqual(cmd["readConcern"], expected)
                counts[expected["level"]] += 1
                more = [s for s in plan.steps if s.command == "getMore"]
                self.assertEqual(len(more), int(expected["level"] == "majority"))
                if more:
                    self.assertIn("readConcern", more[0].expect.fields["events"][0]["command"].absent)
            else:
                key, = set(model.IMAGES).intersection(opts)
                self.assertEqual(cmd["pipeline"][0]["$changeStream"][key], opts[key])
                counts[key] += 1
        self.assertEqual(counts, {"majority": 6, "local": 6, "linearizable": 3,
                                  "fullDocument": 6, "fullDocumentBeforeChange": 6})

    def test_persisting_status(self):
        p = model.invalid_image("client", "fullDocument", "off")
        before, step, after = [s for s in p.steps if model.ERROR in s.rules]
        self.assertEqual(step.expect.fields["events"], [])
        self.assertFalse(step.expect.fields["success"])
        result = {"success": True, "hasError": True, "domain": "server", "events": [],
                  "code": 2, "message": "unknown", "reply": {"ok": 0, "code": 2, "errmsg": "unknown"}}
        env = {}
        check(before.expect, result, env)
        check(after.expect, result, env)
        for change in ({"code": 3}, {"domain": "other"}, {"reply": {**result["reply"], "code": 3}}):
            with self.assertRaises(Violation):
                check(before.expect, {**result, **change}, {})
        for change in ({"message": "changed"}, {"reply": {**result["reply"], "errmsg": "changed"}}):
            with self.assertRaises(Violation):
                check(after.expect, {**result, **change}, env)

    def test_scope(self):
        plan = model.histories()[0]
        self.assertFalse(model.registered(replace(plan, steps=plan.steps[:-1])))
        with self.assertRaises(Unsupported):
            model.invalid_image("client", "fullDocument", "updateLookup")
        with self.assertRaises(Unsupported):
            model.concern("database", "typo")
