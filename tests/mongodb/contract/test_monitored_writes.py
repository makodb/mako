from copy import deepcopy
from dataclasses import replace
import unittest

import contract
from examples import asserted
import published_monitor
import sources
from mongo80 import monitored_writes as model
from mongo80.terms import Contains, Long, OneOf, Unsupported, Violation, check


def get(event, key):
    return event["calls"]["mongoc_apm_command_" + event["phase"] + "_get_" + key]


class MonitoredWrites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        plans = contract.compile_plans("monitored-writes")
        cls.inputs = sources.rows("monitored_writes")
        cls.plans = {(v["suite"], v["testIndex"]): p for v, p in zip(cls.inputs, plans, strict=True)}

    def test_all_writes_are_derived_before_auditing_expected_events(self):
        rows = {r["history"] for r in sources.rows("unified")
                if r["suite"].startswith("command-logging-and-monitoring/monitoring/")
                and r["operations"] in ([m] for m in model.METHODS) and "history" in r}
        self.assertEqual(len(self.plans), 13)
        self.assertTrue({p.name for p in self.plans.values()} <= rows)
        for vector in self.inputs:
            self.assertEqual(set(vector), {"suite", "testIndex", "documents", "arguments"})
            with self.assertRaises(Unsupported):
                model.published({**vector, "expectError": {"isClientError": False}})

    def test_started_event_requires_order_and_exact_statement(self):
        plan = self.plans["updateOne", 0]
        call = plan.steps[-2]
        start, _ = call.expect.fields["callbacks"]
        command = get(start, "command")
        stmt = {"q": {"_id": {"$gt": 1}}, "u": {"$inc": {"x": 1}}}
        body = {"update": call.request["collection"], "updates": [stmt], "ordered": True}
        check(command, {**body, "$db": "contract"}, {})
        check(command, {**body, "updates": [{**stmt, "multi": False, "upsert": False}]}, {})
        self.assertEqual(call.request["filter"], stmt["q"])
        for bad in ({"ordered": False}, {"updates": [{**stmt, "hint": "_id_"}]},
                    {"updates": [{**stmt, "multi": True}]}, {"updates": [stmt, stmt]}):
            with self.assertRaises(Violation):
                check(command, {**body, **bad}, {})
        with self.assertRaises(ValueError):
            asserted({"updates": [stmt]}, Contains({"updates": [Contains(stmt)]}))
        with self.assertRaises(ValueError):
            asserted({"updates": [stmt]}, command)

    def test_server_error_still_completes_command_and_preserves_initial_state(self):
        rejected = 0
        for vector in self.inputs:
            plan = self.plans[vector["suite"], vector["testIndex"]]
            call, read = plan.steps[-2:]
            if model.ERROR not in call.rules:
                continue
            rejected += 1
            first, done = call.expect.fields["callbacks"]
            self.assertEqual((first["phase"], done["phase"]), ("started", "succeeded"))
            self.assertIs(call.expect.fields["success"], False)
            self.assertEqual(read.expect.fields["rows"], vector["documents"])
            code = 11000 if call.command == "insert" else 987
            issue = {"code": code, "index": 0, "errmsg": "invalid write"}
            reply = {"ok": 1, "n": 0, "writeErrors": [issue]}
            pattern = get(done, "reply")
            env = {}
            check(pattern, reply, env)
            error = {"domain": "server", "code": code, "message": "bad input"}
            check(call.expect.fields["error"], error, env)
            for bad in ({"ok": 0}, {"n": 1}, {"writeErrors": []},
                        {"writeErrors": [{**issue, "index": 1}]}):
                with self.assertRaises(Violation):
                    check(pattern, {**reply, **bad}, {})
            with self.assertRaises(Violation):
                check(call.expect.fields["error"], {**error, "code": code + 1}, env)
        self.assertEqual(rejected, 6)

    def test_alternatives_agree_with_actual_batch_without_narrowing_request(self):
        for name in ("deleteOne", "updateOne"):
            call, read = self.plans[name, 0].steps[-2:]
            self.assertEqual(call.request["filter"], {"_id": {"$gt": 1}})
            choice = read.expect.fields["rows"]
            self.assertIsInstance(choice, OneOf)
            a, b = choice.choices
            _, done = read.expect.fields["callbacks"]
            batch = get(done, "reply").fields["cursor"].fields["firstBatch"]
            for before, after in ((a, b), (b, a)):
                env = {}
                check(batch, before, env)
                check(choice, before, env)
                with self.assertRaises(Violation):
                    check(choice, after, env)
            altered = deepcopy(read)
            altered.expect.fields["rows"] = replace(choice, choices=(b, a))
            with self.assertRaisesRegex(ValueError, "invalid monitored write"):
                contract.monitored_write_predicate(altered)

    def test_audit_rejects_a_change_of_namespace_or_nested_field(self):
        call = self.plans["insertOne", 0].steps[-2]
        command = {"insert": "test", "documents": [{"_id": 2, "x": 22}], "ordered": True}
        first = {"commandName": "insert", "databaseName": "db", "command": command}
        done = {"commandName": "insert", "reply": {"ok": 1, "n": 1}}
        group = {"client": "client", "events": [{"commandStartedEvent": first}, {"commandSucceededEvent": done}]}
        source = {"databaseName": "db", "collectionName": "test"}
        published_monitor.audit_write(call, group, source)
        with self.assertRaises(ValueError):
            published_monitor.audit_write(call, group, {**source, "collectionName": "other"})
        del command["documents"][0]["x"]
        with self.assertRaises(ValueError):
            published_monitor.audit_write(call, group, source)

    def test_upsert_id_is_an_integer_in_the_event_and_the_public_reply(self):
        call = self.plans["updateOne", 1].steps[-2]
        _, done = call.expect.fields["callbacks"]
        result = get(done, "reply")
        reply = {"ok": 1, "n": 1, "nModified": 0, "upserted": [{"index": 0, "_id": 4}]}
        check(result, reply, {})
        self.assertEqual(call.expect.fields["reply"].fields["upsertedId"], 4)
        for key in (Long(4), "4", 1):
            with self.assertRaises(Violation):
                check(result, {**reply, "upserted": [{"index": 0, "_id": key}]}, {})
