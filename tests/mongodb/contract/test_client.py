import unittest

import contract
import examples
from mongo80.terms import Contains, IfPresent, ObjectId, Violation, check


class ClientTests(unittest.TestCase):
    def test_server_gates_and_assertions(self):
        self.assertTrue(examples.applicable({"runOnRequirements": [{"minServerVersion": "8.0"}]}))
        self.assertFalse(examples.applicable({"runOnRequirements": [{"maxServerVersion": "7.99"}]}))
        with self.assertRaises(ValueError):
            examples.applicable({"runOnRequirements": [{"topologies": ["replicaset"]}]})
        with self.assertRaises(ValueError):
            examples.implies({"n": True}, {"n": 1}, "reply")
        with self.assertRaises(ValueError):
            examples.implies({"x": {"$$unsetOrMatches": False}}, {"x": True}, "event")
        examples.implies({"x": {"$$unsetOrMatches": False}}, {}, "event")
        with self.assertRaises(ValueError):
            examples.implies({"x": {"$$exists": False}}, {"x": None}, "result")
        with self.assertRaises(ValueError):
            examples.implies({"x": {"$$exists": False}}, Contains({}), "result")
        examples.implies({"x": {"$$exists": False}}, Contains({}, ("x",)), "result")
        examples.implies({"$$type": "object"}, Contains({"x": 1}), "result")
        with self.assertRaises(ValueError):
            examples.implies({"$$type": "object"}, [], "result")
        optional = Contains({"multi": IfPresent(False)})
        examples.implies({"multi": {"$$unsetOrMatches": False}}, optional, "update")
        with self.assertRaises(ValueError):
            examples.implies({"multi": {"$$unsetOrMatches": False}}, Contains({}), "update")
        for item in ({}, {"multi": False}):
            check(optional, item, {})
        for bad in (True, 0, None):
            with self.assertRaises(Violation):
                check(optional, {"multi": bad}, {})

    def test_aggregate_absence_is_observable(self):
        _, default, disabled, enabled = self.steps("aggregate")
        events = default.expect.fields["events"]
        command = events[0]["command"]
        self.assertEqual(command.fields["cursor"], {"batchSize": 2})
        self.assertEqual(len(events), 3)
        for key, value in (("allowDiskUse", False), ("batchSize", 2)):
            with self.assertRaises(Violation):
                check(command, {**command.fields, key: value}, {})
        for step, flag in ((disabled, False), (enabled, True)):
            cmd = step.expect.fields["events"][0]["command"]
            self.assertIs(cmd.fields["allowDiskUse"], flag)
            with self.assertRaises(Violation):
                check(cmd, {k: v for k, v in cmd.fields.items() if k != "allowDiskUse"}, {})

    def test_comments_follow_cursor(self):
        step = self.steps("paged_comment")[1]
        events = step.expect.fields["events"]
        self.assertEqual([e["name"] for e in events], ["find", "getMore", "getMore"])
        for event in events:
            self.assertEqual(event["command"].fields["comment"], {"operation": 7})

    def test_find_and_modify_errors_are_visible_to_the_application(self):
        for history, code in (("duplicate", 11000), ("reject", 121)):
            _, setup, command, read = self.steps(history)
            self.assertEqual(setup.request["api"], "mongoc_collection_write_command_with_opts")
            self.assertFalse(command.expect.fields["success"])
            check(command.expect.fields["error"], {"domain": "server", "code": code,
                                                   "message": "failed"}, {})
            with self.assertRaises(Violation):
                check(command.expect.fields["reply"], {"ok": 0, "code": code, "errmsg": "failed"}, {})
            self.assertEqual(read.expect.fields["rows"], [{"_id": 1, "x": "shared"}])

    def test_id_witness(self):
        [step, follow] = self.steps("identity")
        oid = ObjectId(b"0123456789ab")
        row = {"_id": oid, "tag": "generated"}
        env = {}
        event = {"database": "contract", "name": "insert",
                 "command": {"insert": "c_identity", "documents": [row]}}
        reply = {"success": True, "events": [event], "reply": {"insertedCount": 1, "insertedId": oid}}
        wrong = {**reply, "reply": {"insertedCount": 1, "insertedId": ObjectId(bytes(12))}}
        with self.assertRaises(Violation):
            check(step.expect, wrong, env)
        self.assertEqual(env, {})
        check(step.expect, reply, env)
        event = {"database": "contract", "name": "find",
                 "command": {"find": "c_identity", "filter": {"tag": "generated"}}}
        check(follow.expect, {"success": True, "events": [event], "rows": [row]}, env)

    def test_invalid_update_cannot_hit_server(self):
        step = self.steps("invalid")[1]
        error = {"domain": "command", "invalidArgument": True, "message": "bad argument"}
        check(step.expect, {"events": [], "success": False, "error": error}, {})
        with self.assertRaises(Violation):
            check(step.expect, {"events": [{"name": "update"}], "success": False, "error": error}, {})
        with self.assertRaises(Violation):
            check(step.expect, {"events": [], "success": True}, {})

    def test_count_compiles_to_aggregate(self):
        call = next(s for s in self.steps("batch") if s.request["api"].endswith("_count_documents"))
        [event] = call.expect.fields["events"]
        self.assertEqual(event["name"], "aggregate")
        stages = event["command"].fields["pipeline"]
        self.assertEqual([list(s)[0] for s in stages], ["$match", "$skip", "$limit", "$group"])

    @staticmethod
    def steps(name):
        return next(p.steps for p in contract.compile_plans("client") if p.name == "driver-" + name)
