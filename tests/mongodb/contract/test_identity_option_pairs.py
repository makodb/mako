"""Account option controls, postconditions and sensitive event boundaries."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import fields, identity_option_pairs as cases, stable_client
from mongo80.terms import Binary, Bind, FreshPassword, Ref, Unsupported, Violation, check, same_pattern


class IdentityOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_manual_cells_and_exclusions(self):
        _, manual = ledger.options(self.raw)
        scoped = {k: manual[k] for k in (*cases.ROLES, *cases.USERS)}
        index = option_evidence.planned(scoped, self.raw)
        self.assertEqual((len(scoped), index["cells"], index["distinct"]), (16, 71, 70))
        self.assertEqual(index["totals"]["accepted"]["planned"], 70)
        self.assertEqual(index["totals"]["typePair"]["planned"], 51)
        self.assertEqual(set(cases.options()), {(r["command"], r["path"]) for r in index["options"]
                                                if r["path"] not in ("comment", "pwd", "showCredentials")})
        for row in index["options"]:
            if "invalidType" in row:
                self.assertEqual(row["typePair"]["planned"], 1)
                self.assertEqual(row["invalidType"]["planned"], 1)

    def test_one_isolated_error_and_two_independent_observations(self):
        for plan, (command, path) in zip(self.raw, cases.options(), strict=True):
            bad, before, good, after = plan.steps[-4:]
            self.assertEqual([s.invalid_type for s in plan.steps if s.invalid_type], [path])
            self.assertEqual((good.command, bad.command), (command, command))
            self.assertTrue(option_evidence.only_change(bad.request, good.request, path))
            self.assertEqual(list(fields.values(bad.request, path)), [Binary(b"wrong")])
            self.assertEqual(before.command, after.command)
            self.assertEqual(before.command, "rolesInfo" if command in cases.ROLES else "usersInfo")
            self.assertEqual(same_pattern(before.expect, after.expect), command.endswith("Info"))
            error = {"ok": 0, "code": 14, "errmsg": "wrong type"}
            check(bad.expect, error, {})
            for extra in ({"code": 0}, {"ok": 1}, {"errmsg": ""}, {"writeConcernError": {}},
                          {"roles" if command in cases.ROLES else "users": []}):
                with self.assertRaises(Violation):
                    check(bad.expect, {**error, **extra}, {})

    def test_no_password_or_credentials_in_events(self):
        for raw, client in zip(self.raw, self.client, strict=True):
            self.assertNotEqual(raw.steps[0].request["$db"], client.steps[0].request["database"])
            for step, call in zip(raw.steps, client.steps, strict=True):
                self.assertEqual(call.command, step.command)
                cmd = call.request["command"]
                self.assertIs(cmd.get("showCredentials", False), False)
                if "pwd" in cmd:
                    self.assertIs(type(cmd["pwd"]), FreshPassword)
                event, = call.expect.fields["events"]
                self.assertEqual(event["database"], call.request["database"])
                if call.command in ("createUser", "updateUser"):
                    self.assertIn("client.identity_redaction", call.rules)
                    self.assertNotIn("client.api_omitted", call.rules)
                    self.assertEqual(event["command"], {})
                    with self.assertRaises(Unsupported):
                        stable_client.annotate(call, {"version": "1"})
                    with self.assertRaises(Violation):
                        check(event, {**event, "command": {"extra": True}}, {})
                else:
                    self.assertTrue(same_pattern(event["command"].fields, cmd))
                    self.assertIn("client.api_omitted", call.rules)
                if step.invalid_type:
                    code = call.expect.fields["reply"].fields["code"]
                    self.assertIs(type(code), Bind)
                    self.assertEqual(call.expect.fields["error"].fields["code"], Ref(code.name))

    def test_account_replacement_preserves_owner_and_replaces_public_metadata(self):
        plan, = (p for p in self.raw if p.name == "identity_type_updateUser_customData")
        seed, original, changed = [s.expect.fields["users"][0].fields for s in plan.steps if s.command == "usersInfo"]
        self.assertIs(type(seed["userId"]), Bind)
        self.assertEqual(original["userId"], Ref(seed["userId"].name))
        self.assertEqual(changed["userId"], original["userId"])
        for key in ("customData", "roles", "authenticationRestrictions", "inheritedPrivileges"):
            self.assertFalse(same_pattern(original[key], changed[key]))

    def test_only_after_setup_and_only_on_exact_histories(self):
        for group in (self.raw, self.client):
            for suffix in ("updateUser_roles", "createUser_digestPassword", "rolesInfo_showPrivileges"):
                plan, = (p for p in group if p.name.endswith(suffix))
                start = len(plan.steps) - 3
                self.assertFalse(run.independent_tail(plan, start - 1))
                self.assertTrue(run.independent_tail(plan, start))
                self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), start))
