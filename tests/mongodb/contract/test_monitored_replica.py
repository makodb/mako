"""A failed administrative operation must preserve the configured one-voter primary."""

from dataclasses import replace
import unittest

from mongo80 import monitored_replica as cases, replica
from mongo80.terms import Bind, Ref, Violation, check, resolve
import driver
import run


class ReplicaControls(unittest.TestCase):
    def test_both_addresses_belong_to_the_private_deployment(self):
        plan = cases.history(driver=True)
        self.assertEqual(plan.name, driver.PRIMARY_CONTROL)
        env = {"member": "localhost:22661"}
        commands = [resolve(s.request, env)["command"] for s in plan.steps]
        self.assertEqual(commands[2]["replSetInitiate"]["members"][0]["host"], env["member"])
        self.assertEqual(commands[-6]["replSetSyncFrom"], env["member"])
        changed = replace(plan.steps[-6], request={"command": {"replSetSyncFrom": "localhost:22660"}})
        with self.assertRaisesRegex(ValueError, "initialized primary control"):
            driver.live_primary_control(None, 22661, replace(plan, steps=plan.steps[:-6] + (changed,) + plan.steps[-5:]), env)

    def test_rejections_bracket_the_same_member_and_majority_writes(self):
        wire, client = (cases.history(driver=x) for x in (False, True))
        for plan in (wire, client):
            self.assertEqual(plan.profile, "replica")
            self.assertEqual([s.command for s in plan.steps[:2]], ["insert", "replSetGetConfig"])
            selected = [s for s in plan.steps if s.command in cases.COMMANDS]
            self.assertEqual([s.command for s in selected], [
                "replSetInitiate", "replSetAbortPrimaryCatchUp", "replSetMaintenance",
                "replSetMaintenance", "replSetSyncFrom"])
            for offset in range(2, 27, 5):
                self.assertTrue(run.independent_tail(plan, offset + 1))
                self.assertFalse(run.independent_tail(plan, offset + 2))
                self.assertEqual([s.command for s in plan.steps[offset+1:offset+5]],
                                 ["replSetGetConfig", "replSetGetStatus", "hello", "insert"])
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 3))
        seed = replica.bootstrap().steps[0].request
        self.assertEqual(wire.steps[2].request, seed)
        self.assertEqual(client.steps[2].request["command"]["replSetInitiate"], seed["replSetInitiate"])
        self.assertEqual(client.steps[-6].request["command"]["replSetSyncFrom"], replica.MEMBER)
        self.assertIs(wire.steps[12].request["replSetMaintenance"], True)
        self.assertIs(wire.steps[17].request["replSetMaintenance"], False)
        for step in client.steps:
            event, = step.expect.fields["events"]
            self.assertEqual(event["command"].fields["$readPreference"], {"mode": "primaryPreferred"})
            self.assertNotIn("$readPreference", step.request["command"])
            if step.command == "insert":
                self.assertEqual(event["command"].fields["writeConcern"], {"w": "majority"})
        rows = client.steps[-1].expect.fields["reply"].fields["cursor"].fields["firstBatch"]
        self.assertEqual(rows, [{"_id": n} for n in range(1, 7)])

    def test_repeated_initiation_requires_both_error_channels(self):
        init, idle = cases.history(driver=True).steps[2:8:5]
        body = init.expect.fields
        self.assertFalse(body["success"])
        self.assertEqual(body["reply"].fields["codeName"], "AlreadyInitialized")
        self.assertEqual(body["reply"].fields["code"], 23)
        self.assertEqual(body["error"].fields["code"], 23)
        with self.assertRaises(Violation):
            check(body["error"], {"domain": "server", "code": 14, "message": "bad"}, {})
        reply = idle.expect.fields["reply"]
        driver = idle.expect.fields["error"]
        self.assertIsInstance(reply.fields["code"], Bind)
        self.assertIsInstance(driver.fields["code"], Ref)
        self.assertEqual(driver.fields["code"].name, reply.fields["code"].name)
