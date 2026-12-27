import unittest

from mongo80 import hello_fields as greeting
from mongo80.statistics import encoded_size
from mongo80.terms import Long, Violation, check


class InitialGreeting(unittest.TestCase):
    def test_metadata_caps_are_bson_and_utf8_byte_limits(self):
        plans = {p.name: p for p in greeting.histories()}
        for size in range(511, 514):
            for topology in ("standalone", "router"):
                first, = plans["greeting_" + topology + "_" + str(size)].steps
                self.assertEqual(encoded_size(first.request["client"]), size)
                self.assertGreater(encoded_size(first.request), 512)
                self.assertEqual(first.expect.fields.get("code") is not None, size == 513)
        for name, size in (("at", 128), ("over", 129)):
            request = plans["greeting_utf8_" + name].steps[0].request
            app = request["client"]["application"]["name"]
            self.assertEqual(len(app.encode("utf8")), size)
            self.assertLess(len(app), 128)

    def test_descriptor_must_survive_rejection_and_disappear_when_cleared(self):
        steps = greeting.descriptor().steps
        self.assertEqual(steps[2], steps[4])
        self.assertEqual(steps[2], steps[6])
        self.assertEqual(steps[0], steps[-1])
        with self.assertRaises(Violation):
            check(steps[4].expect, {"ok": 1.}, {})
        with self.assertRaises(Violation):
            check(steps[-1].expect, {"ok": 1., "automationServiceDescriptor": ""}, {})

    def test_malformed_repeats_keep_the_original_client_and_connection(self):
        from option_evidence import only_change
        original, first, client, after, second, marker, malformed, last, third = greeting.typed_repeats().steps
        self.assertEqual(first, second)
        self.assertEqual(second, third)
        self.assertEqual(after, last)
        self.assertEqual(marker.request["speculativeAuthenticate"], {"saslStart": 1})
        self.assertTrue(only_change(client.request, original.request, "client"))
        self.assertTrue(only_change(malformed.request, marker.request, "speculativeAuthenticate"))
        env = {}
        expected = {"ok": 1, "isWritablePrimary": True, "maxWireVersion": 25, "connectionId": 17}
        check(original.expect, expected, env)
        for success in (after, marker, last):
            check(success.expect, expected, env)
            with self.assertRaises(Violation):
                check(success.expect, {**expected, "connectionId": 18}, env)
        for rejection in (client, malformed):
            check(rejection.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})
            with self.assertRaises(Violation):
                check(rejection.expect, {"ok": 0, "code": 186, "errmsg": "mutation"}, {})

    def test_independent_repeat_prediction_and_bounded_continuation(self):
        from dataclasses import replace
        import run
        plan = greeting.typed_repeats()
        client = plan.steps[2]
        self.assertEqual(client.review.rule, "greeting.repeat_once")
        check(client.review.expect, {"ok": 0, "code": 186, "errmsg": "mutation"}, {})
        with self.assertRaises(Violation):
            check(client.review.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})
        self.assertFalse(run.independent_tail(plan, 1))
        self.assertTrue(run.independent_tail(plan, 3))
        self.assertTrue(run.independent_tail(plan, 7))
        changed = replace(plan, steps=plan.steps[:-1])
        self.assertFalse(run.independent_tail(changed, 3))

    def test_rejected_mutation_cannot_change_connection_or_advertised_name(self):
        start, before, _, changed, continued, after = greeting.connection().steps
        env = {}
        result = {"ok": 1, "isWritablePrimary": True, "connectionId": Long(17), "maxWireVersion": 25}
        check(start.expect, result, env)
        with self.assertRaises(Violation):
            check(continued.expect, {**result, "connectionId": Long(18)}, env)
        check(continued.expect, result, env)
        self.assertEqual(before, after)
        original = start.request["client"]
        row, = after.expect.fields["cursor"].fields["firstBatch"]
        current = {"connectionId": 17, "appName": original["application"]["name"], "clientMetadata": original}
        check(row, current, env)
        for bad in ({"clientMetadata": changed.request["client"]}, {"appName": "replacement"},
                    {"connectionId": 18}, {"clientMetadata": greeting.BASE}):
            with self.assertRaises(Violation):
                check(row, {**current, **bad}, env)
