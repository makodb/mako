import unittest

import contract
from mongo80 import fields, replica, topology
from mongo80.terms import ConfigReplyVersion, ConfigVersion, Long, Millis, Ref, Timestamp, Unsupported, Violation
from mongo80.terms import check, resolve
import run


class TopologyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p for p in contract.compile_plans("topology")}

    def test_versions_follow_private_member_and_bounded_positive_revision(self):
        commands = [s for s in self.cases["topology_tags"].steps if s.command == "replSetReconfig"]
        for initial in (6, Long(12)):
            env = {"member": "localhost:13002", "version": initial}
            for index, (step, tag) in enumerate(zip(commands, ("east", "west"), strict=True), 1):
                doc = resolve(step.request, env)["replSetReconfig"]
                self.assertIs(type(doc["version"]), int)
                self.assertEqual(doc["version"], initial + index)
                self.assertEqual(doc["members"], [{"_id": 0, "host": env["member"], "tags": {"region": tag}}])
                expected = ConfigVersion(Ref("version"), index)
                check(expected, Long(initial + index), env)
                with self.assertRaises(Violation):
                    check(expected, initial + index - 1, env)
        for base in (True, 0, 1.0, 2**31 - 1):
            with self.assertRaises(Violation):
                resolve(commands[0].request, {"version": base, "member": "localhost:13002"})

    def test_ineffective_changes_cannot_update_a_version_or_mutate_a_past_request(self):
        p = topology.Primary("bad")
        with self.assertRaises(Unsupported):
            p.reconfigure(region="east")
        p.config()
        with self.assertRaises(Unsupported):
            p.reconfigure(region="east")
        p.confirm()
        p.reconfigure(invalid="votes")
        p.config()
        p.reconfigure(invalid="buildIndexes")
        p.config()
        self.assertEqual(p.version.offset, 0)
        p.reconfigure(region="east")
        self.assertEqual(p.version.offset, 1)
        first, second, last = (s for s in p.model.steps if s.command == "replSetReconfig")
        for s in (first, second):
            self.assertEqual(s.request["replSetReconfig"]["members"][0]["tags"], {})
            check(s.expect, {"ok": 0}, {})
            self.assertEqual(s.request["replSetReconfig"]["version"], last.request["replSetReconfig"]["version"])

    def test_serialized_configuration_version_is_always_positive_int32(self):
        standalone = replica.bootstrap().steps[2].expect
        server = self.cases["topology_inspect"].steps[0].expect
        client = next(topology.clients()).steps[0].expect.fields["reply"]
        for response in (standalone, server, client):
            version = response.fields["config"].fields["version"]
            self.assertIsInstance(version, ConfigReplyVersion)
            for value in (1, 2**31 - 1):
                env = {}
                check(version, value, env)
                if response is not standalone:
                    self.assertEqual(env["version"], value)
            for wrong in (True, 1.0, Long(1), 0, -1, 2**31):
                env = {}
                with self.assertRaisesRegex(Violation, "positive int32"):
                    check(version, wrong, env)
                self.assertEqual(env, {})

    def test_config_visibility_and_majority(self):
        inspect = self.cases["topology_inspect"]
        before, required, after = inspect.steps[:3]
        env = {"member": "localhost:3000"}
        cfg = {"_id": replica.SET_NAME, "version": 5, "protocolVersion": Long(1),
               "writeConcernMajorityJournalDefault": True,
               "members": [{"_id": 0, "host": env["member"], "arbiterOnly": False, "hidden": False,
                            "priority": 1.0, "secondaryDelaySecs": Long(0), "buildIndexes": True,
                            "votes": 1, "tags": {}}]}
        check(before.expect, {"ok": 1, "config": cfg}, env)
        check(required.expect, {"ok": 1, "config": cfg, "commitmentStatus": True}, env)
        check(required.expect, {"ok": 1, "config": cfg, "commitmentStatus": False}, env)
        committed = self.cases["topology_tags"].steps[1]
        check(committed.expect, {"ok": 1, "config": cfg, "commitmentStatus": True}, {"member": env["member"]})
        with self.assertRaises(Violation):
            check(committed.expect, {"ok": 1, "config": cfg, "commitmentStatus": False}, {"member": env["member"]})
        check(after.expect, {"ok": 1, "config": cfg}, env)
        for step, change in ((required, {}), (required, {"commitmentStatus": 1}),
                             (after, {"commitmentStatus": True}), (after, {"config": dict(cfg, version=6)})):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "config": cfg, **change}, env)

    def test_operation_times_must_obey_commit_bound(self):
        step = self.cases["topology_optimes"].steps[-1]
        pattern = step.expect.fields["optimes"]
        optime = {"ts": Timestamp(9), "t": Long(2)}
        values = {k: Millis(1) if k.endswith("WallTime") else optime for k in pattern.fields}
        check(pattern, values, {})
        check(pattern, dict(values, lastCommittedOpTime=dict(optime, ts=Timestamp(10))), {})
        with self.assertRaises(Violation):
            check(pattern, dict(values, readConcernMajorityOpTime=dict(optime, ts=Timestamp(10))), {})
        for key in ("writtenOpTime", "lastWrittenWallTime"):
            with self.assertRaises(Violation):
                check(pattern, {k: v for k, v in values.items() if k != key}, {})

    def test_private_admin_requests_cannot_change_another_history(self):
        groups = list(run.deployments(run.selected("topology", None)))
        self.assertEqual(len(groups), 8)
        repeats = [group for _, group in groups if any("topology_repeat_primary_" in h.name for h in group)]
        self.assertEqual(len(repeats), 2)
        self.assertEqual({group[-1].name for group in repeats},
                         {"topology_repeat_primary_wire", "driver-topology_repeat_primary_client"})
        for _, group in groups:
            self.assertEqual(group[0].name, replica.BOOTSTRAP)
            if any(s.command in replica.PRIVATE_COMMANDS for h in group for s in h.steps):
                self.assertEqual(len(group), 2)
        for name in ("sync", "maintenance", "stepdown"):
            steps = self.cases["topology_" + name].steps
            for i, step in enumerate(steps):
                if step.command in replica.PRIVATE_COMMANDS:
                    self.assertEqual([s.command for s in steps[i + 1:i + 3]], ["hello", "replSetGetStatus"])
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1}, {})

    def test_only_deployment_member_is_a_string_reference(self):
        self.assertTrue(fields.compatible("string", replica.MEMBER))
        self.assertFalse(fields.compatible("string", Ref("cursor")))
        self.assertFalse(fields.compatible("long", replica.MEMBER))
        self.assertFalse(fields.compatible("namespace", replica.MEMBER))
