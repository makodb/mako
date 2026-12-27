from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import bsoncodec
import contract
from mongo80 import user_cases
from mongo80.terms import Binary, FreshPassword, Unsupported, Violation, check
from mongo80.users import MECHANISMS, SHA256, Users
import run
import wire


class UserTests(unittest.TestCase):
    def test_runtime_inputs_have_no_bson_encoding_or_reusable_value(self):
        raw = user_cases.lifecycle().steps[0].request
        driver, = user_cases.clients()
        call = driver.steps[0].request
        self.assertIsInstance(raw["pwd"], FreshPassword)
        self.assertIsInstance(call["command"]["pwd"], FreshPassword)
        with self.assertRaises(ValueError):
            bsoncodec.encode(raw)
        for request in (raw, call):
            generator = Mock(return_value="offline-marker")
            resolved = bsoncodec.prepare_request(request, generate=generator)
            generator.assert_called_once_with(32)
            self.assertNotIn("offline-marker", repr(request))
            result = bsoncodec.decode(bsoncodec.encode(resolved))
            self.assertEqual(result.get("command", result)["pwd"], "offline-marker")
        with self.assertRaises(ValueError):
            bsoncodec.prepare_request({"find": "items", "pwd": FreshPassword()})

    def test_recreation_requires_a_new_uuid_and_hides_sensitive_fields(self):
        plan = user_cases.lifecycle()
        first, changed, _, rotated, _, fresh = [s for s in plan.steps if s.command == "usersInfo"]
        db = first.request["$db"]
        identity = Binary(bytes(range(16)), 4)
        user = {"db": db, "_id": db + ".pilot", "user": "pilot", "userId": identity, "roles": [],
                "mechanisms": [SHA256]}
        env = {}
        check(first.expect, {"ok": 1, "users": [{**user, "customData": {"n": 1, "old": True}}]}, env)
        for step in (changed, rotated):
            current = {**user, "customData": {"n": 2}}
            check(step.expect, {"ok": 1, "users": [current]}, env)
            for bad in ({"userId": Binary(bytes(16), 4)}, {"credentials": {}}, {"pwd": "offline-marker"},
                        {"customData": {"n": 2, "old": True}}):
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1, "users": [{**current, **bad}]}, env)
        with self.assertRaises(Violation):
            check(fresh.expect, {"ok": 1, "users": [user]}, env)
        check(fresh.expect, {"ok": 1, "users": [{**user, "userId": Binary(bytes(16), 4)}]}, env)

    def test_irreversible_mechanism_reduction_requires_a_new_password_to_expand(self):
        plan = user_cases.methods()
        error = plan.steps[4]
        self.assertEqual(error.expect.fields["ok"].value, 0)
        self.assertEqual(plan.steps[3].expect, plan.steps[5].expect)
        self.assertNotIn("pwd", error.request)
        self.assertIsInstance(plan.steps[6].request["pwd"], FreshPassword)
        self.assertEqual(plan.steps[7].expect.fields["users"][0].fields["mechanisms"].members, list(MECHANISMS))

    def test_readback_separates_granted_from_inherited_permissions(self):
        steps = user_cases.membership().steps
        user = steps[10].expect.fields["users"][0].fields
        self.assertEqual([r["role"] for r in user["roles"].members], ["auditor", "editor"])
        self.assertEqual([r["role"] for r in user["inheritedRoles"].members], ["auditor", "editor", "reader"])
        self.assertEqual(user["inheritedPrivileges"].grants,
                         (("notes", "find"), ("reports", "find"), ("reports", "insert")))
        self.assertEqual(len(steps[11].expect.fields["users"].members), 1)
        self.assertEqual(len(steps[14].expect.fields["users"].members), 2)

    def test_bulk_and_cross_database_selection(self):
        steps = user_cases.selection().steps
        both, remaining = steps[6], steps[8]
        rows = both.expect.fields["users"].members
        self.assertEqual(len({r.fields["db"] for r in rows}), 2)
        self.assertEqual(len({r.fields["userId"] for r in rows}), 2)
        self.assertEqual(remaining.expect.fields["users"].members, rows[1:])
        plans = contract.compile_plans("users")
        self.assertTrue(all(len(group) == 1 for _, group in run.deployments(plans)))

    def test_raw_account_fields_and_credential_retrieval_are_outside_the_catalog(self):
        u = Users("guards")
        with self.assertRaises(Unsupported):
            u.write("createUser", "pilot", pwd="offline-marker", roles=[], mechanisms=[SHA256])
        u.create("pilot")
        with self.assertRaises(Unsupported):
            u.info("pilot", showCredentials=True)
        step = u.finish().steps[0]
        for request in ({**step.request, "pwd": "offline-marker"},
                        {"usersInfo": 1, "showCredentials": True, "$db": u.database}):
            plan = replace(u.finish(), steps=(replace(step, request=request),))
            with self.assertRaisesRegex(ValueError, "public account"):
                contract.validate([plan], contract.rulebook())

    def test_untrusted_failure_details_cannot_enter_reports_or_console(self):
        report = {"failures": [], "passedSteps": 0, "passedHistories": 0}
        deployment = Mock(profile="standalone", port=20001)
        with patch.object(wire, "connect"), patch("builtins.print") as output, patch.object(
                wire, "exchange", side_effect=Violation("offline-marker")):
            run.execute("memory", [user_cases.lifecycle()], deployment, report, None)
        self.assertEqual(len(report["failures"]), 1)
        self.assertNotIn("offline-marker", repr(report))
        self.assertNotIn("offline-marker", repr(output.call_args_list))

    def test_c_sensitive_events_are_wholly_redacted(self):
        plan, = user_cases.clients()
        for step in plan.steps:
            if step.command not in ("createUser", "updateUser"):
                continue
            event, = step.expect.fields["events"]
            check(event["command"], {}, {})
            with self.assertRaises(Violation):
                check(event["command"], {"comment": "metadata"}, {})

    def test_recovery_keeps_only_previously_bound_user_identity(self):
        plan = user_cases.lifecycle("restart", reopen=True)
        step, = [s for s in plan.steps if s.reopen_before]
        self.assertEqual(step.preserve, ("users_restart_id0",))
        for invalid in (replace(step, preserve=("unbound",)), replace(step, reopen_before=False),
                        replace(step, preserve=())):
            steps = tuple(invalid if s.reopen_before else s for s in plan.steps)
            with self.assertRaisesRegex(ValueError, "persistent identity|unbound handles"):
                contract.validate([replace(plan, steps=steps)], contract.rulebook())
