import unittest

from mongo80 import role_resources as scope
from mongo80.terms import Violation, check


class ResourceDefinitions(unittest.TestCase):
    def test_only_disposable_unassigned_definitions_and_no_mutating_action(self):
        resources = []
        for plan in scope.histories():
            self.assertEqual(plan.profile, "standalone")
            for step in plan.steps:
                cmd = step.request
                self.assertIn(step.command, {"createRole", "grantPrivilegesToRole", "revokePrivilegesFromRole",
                                             "rolesInfo", "updateRole", "dropRole"})
                self.assertTrue(cmd[step.command].startswith("spec_read_scope_"))
                self.assertFalse(cmd.get("roles"))
                self.assertIn(cmd["$db"], ("admin", scope.LOCAL + "_cluster", scope.LOCAL + "_any"))
                for spec in cmd.get("privileges", []):
                    self.assertIn(spec["actions"], (["find"], ["serverStatus"]))
                    if "role.resource" in step.rules:
                        resources.append(spec["resource"])
            self.assertEqual(plan.steps[-2].command, "dropRole")
            self.assertEqual(plan.steps[-1].expect.fields["roles"], [])
        for resource in scope.RESOURCES.values():
            self.assertIn(resource, resources)

    def test_catalog_distinguishes_bucket_names_and_wildcard_scopes(self):
        for label, resource in scope.RESOURCES.items():
            h = scope.declared(label, resource)
            repeated = h.steps[8]
            item, = repeated.expect.fields["roles"]
            direct = item.fields["privileges"]
            inherited = item.fields["inheritedPrivileges"]
            grant, = h.steps[1].request["privileges"]
            returned = scope.canonical(grant)
            if resource.get("db") == "":
                self.assertNotIn("db", returned["resource"])
                self.assertEqual(grant["resource"]["db"], "")
                twin = scope.declared(label + "_implicit", returned["resource"])
                self.assertEqual(twin.steps[8].expect.fields["roles"][0].fields["privileges"], direct)
            for expected in (direct, inherited):
                check(expected, [returned, scope.FIND], {})
                with self.assertRaises(Violation):
                    check(expected, [returned, returned, scope.FIND], {})
                for other in scope.RESOURCES.values():
                    if other != resource:
                        with self.assertRaises(Violation):
                            check(expected, [scope.canonical({**grant, "resource": other}), scope.FIND], {})
            after, = h.steps[10].expect.fields["roles"]
            check(after.fields["privileges"], [scope.FIND], {})
