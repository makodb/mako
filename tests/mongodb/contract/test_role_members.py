import unittest

from mongo80 import idl_inputs, role_members
from mongo80.terms import FreshPassword, Number
import sources


class Members(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}

    def status(self, values, name="RoleNameOrString"):
        return idl_inputs.matches({"array": name}, values, self.types, {})

    def test_local_roles_and_database_qualified_names(self):
        F = idl_inputs.Form
        named = {"role": "reader", "db": "books"}
        self.assertIs(self.status([named, "writer"]), F.CHECKED)
        self.assertIs(self.status([named], "RoleName"), F.CHECKED)
        self.assertIs(self.status(["reader"], "RoleName"), F.CUSTOM)
        self.assertIs(self.status([{**named, "extra": 1}]), F.CUSTOM)
        self.assertIs(self.status(["reader", {"role": "x"}]), F.OUTSIDE)
        self.assertIs(self.status(["reader", named, 1]), F.OUTSIDE)
        self.assertIs(self.status([]), F.CHECKED)  # Length requirements vary by command.

    def test_reject_each_member_without_changing_metadata(self):
        cases = tuple(role_members.histories(driver=False))
        self.assertEqual(len(cases), 8)
        self.assertEqual({plan.steps[-2].command for plan in cases}, set(role_members.COMMANDS))
        for plan in cases:
            valid, after = plan.steps[-2:]
            db = valid.request["$db"]
            self.assertEqual(valid.request["roles"], [{"role": "base", "db": db}])
            self.assertIs(self.status(valid.request["roles"]), idl_inputs.Form.CHECKED)
            offset = next(i for i, s in enumerate(plan.steps) if "declaration.role_member" in s.rules)
            self.assertFalse(role_members.independent(plan, offset))
            self.assertTrue(role_members.independent(plan, offset + 1))
            before = plan.steps[offset + 1]
            self.assertEqual(after.command, before.command)
            self.assertNotEqual(before.expect, after.expect)
            invalid = plan.steps[offset:-2:2]
            checks = plan.steps[offset + 1:-2:2]
            self.assertEqual(len(invalid), 7)
            self.assertEqual(invalid[-1].request["roles"], ["base", 1])
            for bad, check in zip(invalid, checks, strict=True):
                roles = bad.request["roles"]
                self.assertIs(self.status(roles), idl_inputs.Form.OUTSIDE)
                self.assertEqual(bad.request, {**valid.request, "roles": roles})
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                self.assertEqual(check, before)
                if "pwd" in bad.request:
                    self.assertIs(type(bad.request["pwd"]), FreshPassword)
                self.assertFalse(check.request.get("showCredentials", False))

    def test_redact_account_commands_only(self):
        for plan in role_members.histories(driver=True):
            target = plan.steps[-2]
            event, = target.expect.fields["events"]
            body = event["command"]
            if target.command in ("createUser", "updateUser"):
                self.assertEqual(body, {})
            else:
                self.assertEqual(body.fields["roles"], target.request["command"]["roles"])
