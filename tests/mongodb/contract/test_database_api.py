from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import bsoncodec
import driver
import run
from mongo80 import database_api as model
from mongo80.terms import FreshPassword, Violation, check


class DirectDatabaseCalls(unittest.TestCase):
    def test_drop_uses_one_disposable_database(self):
        drop, users = model.histories()
        self.assertEqual(run.selected(model.SUITE, None), [drop, users])
        create, listed, helper, absent = drop.steps
        self.assertEqual(create.request["database"], model.DATABASE)
        self.assertEqual(helper.request["api"], "mongoc_database_drop")
        self.assertEqual(helper.request["database"], model.DATABASE)
        self.assertEqual(listed.request, absent.request)
        self.assertEqual(listed.expect.fields["reply"].fields["databases"], [{"name": model.DATABASE}])
        self.assertEqual(absent.expect.fields["reply"].fields["databases"], [])
        self.assert_rejected(drop, helper, 2, {"database": "other"})

    def assert_rejected(self, plan, step, index, fields):
        altered = replace(step, request={**step.request, **fields})
        bad = replace(plan, steps=plan.steps[:index] + (altered,) + plan.steps[index+1:])
        with self.assertRaisesRegex(ValueError, "database helper"):
            contract.validate([bad], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "database helper"):
            list(driver.inputs(bad))

    def test_private_accounts_require_disposable_inputs_and_tls(self):
        plan = model.users()
        self.assertEqual(plan.profile, "secure")
        self.assertEqual(list(run.deployments([plan])), [("secure", [plan])])
        with self.assertRaisesRegex(ValueError, "TLS"):
            driver.invoke("driver", 1234, plan)
        with self.assertRaises(ValueError):
            list(driver.inputs(replace(plan, profile="standalone")))
        commands = [s.request["command"] for s in plan.steps if model.ADD in s.rules]
        self.assertTrue(all(type(c["pwd"]) is FreshPassword for c in commands))
        self.assertNotIn("roles", commands[0])
        self.assertEqual(commands[2]["roles"], [])
        for index, call in enumerate(plan.steps):
            if model.ADD in call.rules:
                cmd = call.request["command"]
                self.assert_rejected(plan, call, index, {"command": {**cmd, "pwd": "fixed"}})
                self.assertEqual(call.expect.fields["events"][0]["command"], {})
            if model.LIST in call.rules:
                cmd = call.request["command"]
                self.assert_rejected(plan, call, index, {"command": {**cmd, "showCredentials": True}})
            if model.CLEAR in call.rules:
                self.assert_rejected(plan, call, index, {"database": "admin"})
        data = [bsoncodec.decode(b) for b in driver.inputs(plan)]
        for i, call in enumerate(plan.steps):
            if call.request.get("username") == "auditor":
                source, = [req["command"] for req in data if req.get("command", {}).get("createUser") == "auditor"]
                self.assertEqual(data[i]["password"], source["pwd"])
                self.assertNotIn("password", call.request)

    def test_denied_removal_is_visible_and_preserves_membership(self):
        plan = model.users()
        denied, = [s for s in plan.steps if model.ACCESS in s.rules]
        event = {"name": "dropUser", "database": model.ACCOUNTS, "command": {"dropUser": "idle"}}
        failed = {"events": [event], "success": False, "error": {"domain": "server", "code": 13, "message": "denied"}}
        check(denied.expect, failed, {})
        with self.assertRaises(Violation):
            check(denied.expect, {"events": [event], "success": True}, {})
        views = [s.expect.fields["reply"] for s in plan.steps if model.LIST in s.rules]
        self.assertEqual(len(views), 5)
        self.assertEqual(views[0], views[1])
        idle = {"db": model.ACCOUNTS, "user": "idle", "roles": []}
        auditor = {"db": model.ACCOUNTS, "user": "auditor",
                   "roles": [{"role": "inspect", "db": model.ACCOUNTS}],
                   "customData": {"project": "lake", "level": 2}}
        check(views[1], {"ok": 1, "users": [auditor, idle]}, {})
        check(views[2], {"ok": 1, "users": [auditor]}, {})
        check(views[4], {"ok": 1, "users": []}, {})
        for field in ("credentials", "pwd"):
            exposed = {**deepcopy(auditor), field: {}}
            with self.assertRaises(Violation):
                check(views[2], {"ok": 1, "users": [exposed]}, {})
        with self.assertRaises(Violation):
            check(views[4], {"ok": 1, "users": [idle]}, {})
