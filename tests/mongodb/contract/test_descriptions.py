from dataclasses import replace
import unittest

import contract
import driver
import run
from mongo80 import descriptions as model, replica
from mongo80.terms import Long, Violation, check


class Descriptions(unittest.TestCase):
    def test_capacity_limits_are_exact_and_use_integral_bson(self):
        fields = {"ok": 1, "isWritablePrimary": True, "maxWireVersion": 25, "maxBsonObjectSize": 16 << 20,
                  "maxWriteBatchSize": 100_000, "maxMessageSizeBytes": 48_000_000}
        for profile in model.PROFILES:
            role = {"replica": {"setName": replica.SET_NAME}, "router": {"msg": "isdbgrid"}}.get(profile, {})
            valid = {**fields, **role}
            check(model.hello(profile), valid, {})
            for key in ("maxBsonObjectSize", "maxWriteBatchSize", "maxMessageSizeBytes", "maxWireVersion"):
                for value in (valid[key] + 1, float(valid[key]), True):
                    with self.assertRaises(Violation):
                        check(model.hello(profile), {**valid, key: value}, {})
            legacy = {**valid, "ismaster": True}
            del legacy["isWritablePrimary"]
            check(model.hello(profile, legacy=True), legacy, {})
            with self.assertRaises(Violation):
                check(model.hello(profile), legacy, {})

    def test_snapshot_identity_and_times_survive_source_release(self):
        plan = model.session("standalone", True)
        by = lambda name: [c for c in plan.steps if c.request["api"] == model.APIS[name]]
        for field in ("id", "last_update_time", "round_trip_time"):
            first, *later = by(field)
            env = {}
            item = {"success": True, "events": [], "value": Long(58)}
            check(first.expect, item, env)
            for s in later:
                check(s.expect, item, env)
                with self.assertRaises(Violation):
                    check(s.expect, {**item, "value": Long(59)}, env)
        self.assertEqual([s.expect.fields["count"] for s in by("list")], [0, 1])
        self.assertEqual([s.request["from"] for s in by("new_copy")], ["current", "array"])
        self.assertEqual(len(by("release")), 2)
        error = by("select")[0].expect
        check(error, {"success": False, "selectionError": True, "events": []}, {})
        with self.assertRaises(Violation):
            check(error, {"success": False, "selectionError": False, "events": []}, {})

    def test_private_destination_and_profile_controls(self):
        suites = run.selected("descriptions", None)
        self.assertIn(replica.BOOTSTRAP, [p.name for p in suites])
        self.assertIn(replica.ROUTER_INIT, [p.name for p in suites])
        api = set()
        for plan in model.clients():
            uri = driver.connection_string(10001, plan, None)
            self.assertEqual("compressors=zlib" in uri, plan.codec == "zlib")
            self.assertEqual("directConnection=false" in uri, plan.profile == replica.ROUTER)
            for step in plan.steps:
                api.add(step.request["api"])
                self.assertEqual(step.expect.fields["events"], [])
                if step.request["api"] == model.APIS["host"]:
                    env = {model.ADDRESS.name: "127.0.0.1:10001"}
                    check(step.expect.fields["value"], env[model.ADDRESS.name], env)
                    with self.assertRaises(Violation):
                        check(step.expect.fields["value"], "127.0.0.1:10002", env)
        self.assertTrue(set(model.APIS.values()) <= api)

    def test_altered_description_lifetimes_are_rejected_offline(self):
        plan = model.session("standalone", True)
        destroy = next(i for i, s in enumerate(plan.steps) if s.request["api"] == model.APIS["destroy"])
        for altered in (replace(plan, codec="unsupported"), replace(plan, steps=plan.steps[:destroy]),
                        replace(plan, steps=plan.steps[:destroy] + plan.steps[destroy+1:])):
            with self.assertRaisesRegex(ValueError, "lifetime"):
                contract.validate([altered], contract.rulebook(), "client")
