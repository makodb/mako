import unittest

import contract
from mongo80 import role_cases
from mongo80.roles import BUILTINS, Roles
from mongo80.terms import Privileges, Unsupported, Violation, check


def entry(step, name):
    rows = step.expect.fields["roles"].members
    role, = [r for r in rows if r.fields["role"] == name]
    return role.fields


class RoleTests(unittest.TestCase):
    def test_fragment_resolves_every_path_after_revocation(self):
        views = [step.expect.fields["userFragment"].fields for step in role_cases.fragments().steps
                 if step.command == "rolesInfo" and "role.fragment" in step.rules]
        self.assertEqual(len(views), 4)
        first, both, single, again = views
        self.assertEqual({r["role"] for r in both["roles"].members}, {"edit", "report"})
        self.assertEqual({r["role"] for r in both["inheritedRoles"].members}, {"base", "edit", "report"})
        self.assertEqual(both["inheritedPrivileges"], again["inheritedPrivileges"])
        self.assertIn(("items", "find"), first["inheritedPrivileges"].grants)
        self.assertNotIn(("items", "find"), single["inheritedPrivileges"].grants)
        self.assertIn(("items", "find"), again["inheritedPrivileges"].grants)
        with self.assertRaises(Violation):
            check(both["inheritedRoles"], both["roles"].members, {})

    def test_privilege_sets_allow_grouping_but_not_expansion(self):
        r = Roles("relations")
        actions = Privileges(r.database, (("items", "find"), ("items", "update")))
        check(actions, [r.resource("items", "update", "find")], {})
        check(actions, [r.resource("items", "find"), r.resource("items", "update")], {})
        for invalid in ([r.resource("items", "find")], [r.resource("", "update", "find")],
                        [r.resource("items", "find", "update", "remove")],
                        [r.resource("items", "update", "find"), r.resource("orders", "find")],
                        [{"resource": {"db": "other", "collection": "items"}, "actions": ["find", "update"]}],
                        [r.resource("items", "find", "update"), {"resource": None, "actions": []}]):
            with self.assertRaises(Violation):
                check(actions, invalid, {})

    def test_diamond_inheritance_and_dependent_refresh(self):
        r = Roles("closure")
        steps = role_cases.graph(r).steps
        both = entry(steps[6], "both")
        self.assertEqual(both["privileges"].grants, (("items", "remove"),))
        self.assertEqual(both["roles"].members, [r.ref("left"), r.ref("right")])
        self.assertEqual(both["inheritedRoles"].members, [r.ref(n) for n in ("left", "reader", "right")])
        self.assertEqual(len(both["inheritedPrivileges"].grants), 4)
        after = entry(steps[8], "both")["inheritedPrivileges"]
        self.assertEqual(after.grants, (("items", "find"), ("items", "remove"), ("orders", "find")))
        refreshed = entry(steps[10], "both")["inheritedPrivileges"]
        self.assertIn(("orders", "update"), refreshed.grants)
        self.assertNotIn(("orders", "find"), refreshed.grants)
        replaced = entry(steps[12], "both")
        self.assertEqual(replaced["roles"].members, [r.ref("reader")])
        self.assertEqual(replaced["privileges"], both["privileges"])
        self.assertEqual(steps[-2].expect.fields["n"].value, 4)

    def test_resource_matching_and_action_subtraction(self):
        steps = role_cases.permissions().steps
        before = entry(steps[3], "editor")["privileges"]
        self.assertEqual(entry(steps[5], "editor")["privileges"], before)
        self.assertIn(("", "find"), before.grants)
        self.assertNotIn(("items", "find"), before.grants)
        after = entry(steps[7], "editor")["privileges"]
        self.assertEqual(after.grants, (("", "update"), ("items", "remove"), ("other", "find")))
        self.assertEqual(entry(steps[9], "editor")["privileges"].grants, (("items", "update"),))
        self.assertEqual(steps[-1].expect.fields["roles"].members, [])

    def test_restrictions_are_opt_in_and_invalid_updates_are_atomic(self):
        steps = role_cases.restrictions().steps
        hidden, visible = (s.expect.fields["roles"].members[0] for s in steps[1:3])
        self.assertIn("authenticationRestrictions", hidden.absent)
        value = visible.fields["authenticationRestrictions"]
        check(value, [[{"clientSource": ["127.0.0.1"]}]], {})
        with self.assertRaises(Violation):
            check(value, [{"clientSource": ["127.0.0.1"]}], {})
        self.assertEqual(steps[5].expect.fields["ok"].value, 0)
        self.assertEqual(steps[4].expect, steps[6].expect)
        self.assertEqual(entry(steps[6], "reports")["privileges"].grants, ())

    def test_builtins_survive_drop_all(self):
        steps = role_cases.inventory().steps
        inventory = steps[-2].expect.fields["roles"]
        self.assertEqual({m.fields["role"] for m in inventory.members}, set(BUILTINS))
        self.assertTrue(all(m.fields["isBuiltin"] for m in inventory.members))
        self.assertEqual([s.expect.fields["n"].value for s in (steps[-3], steps[-1])], [1, 0])

    def test_recovery_has_flush_and_role_readback(self):
        plans = contract.compile_plans("roles")
        recovery, = [h for h in plans if h.name == "roles_reopen"]
        reads = [(i, s) for i, s in enumerate(recovery.steps) if s.reopen_before]
        (i, step), = reads
        self.assertEqual(recovery.steps[i - 1].command, "fsync")
        self.assertEqual(step.expect, recovery.steps[i - 2].expect)

    def test_graph_domain_guards_do_not_change_current_roles(self):
        r = Roles("guards")
        r.write("createRole", "a", privileges=[], roles=[])
        r.write("createRole", "b", privileges=[], roles=["a"])
        for op, params in (("grantRolesToRole", {"roles": ["b"]}),
                           ("updateRole", {"roles": ["unknown"]}),
                           ("dropRole", {}),
                           ("updateRole", {"privileges": [r.resource("items", "nonexistent")] })):
            with self.assertRaises(Unsupported):
                r.write(op, "a", **params)
            self.assertEqual(len(r.steps), 2)
            self.assertEqual(r.catalog["a"].parents, set())
        with self.assertRaises(Unsupported):
            r.info(showPrivileges=1)
