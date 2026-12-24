import unittest
from dataclasses import replace

import contract
from mongo80 import qualified_roles as q
from mongo80.client import ComparedCall
from mongo80.terms import Bind, Ref, Unsupported, Violation, check, same_pattern


class QualifiedRoleTests(unittest.TestCase):
    def setUp(self):
        self.wire = q.Scenario(False).finish()
        self.client = q.Scenario(True).finish()

    def test_rejections_leave_no_side_effects(self):
        p = q.Scenario(False)
        p.setup()
        state = [p.graph.row(k) for k in sorted(p.graph.parents)]
        for action, key, parent in (
            ("createRole", (q.LEFT, "other"), q.SECOND),
            ("updateRole", q.FIRST, q.SECOND),
            ("grantRolesToRole", q.FIRST, q.SECOND),
            ("grantRolesToRole", q.BRANCH, q.ROOT),
            ("updateRole", q.ROOT, q.ROOT),
        ):
            self.assertFalse(p.graph.change(action, key, [parent]))
            self.assertEqual([p.graph.row(k) for k in sorted(p.graph.parents)], state)
        for refs in ([q.FIRST, q.FIRST], [(q.LEFT, "missing")]):
            with self.assertRaises(Unsupported):
                p.graph.change("updateRole", q.BRANCH, refs)
        errors = [s for s in self.wire.steps if "role.qualified_reject" in s.rules]
        self.assertEqual(len(errors), 4)
        for s in errors:
            check(s.expect, {"ok": 0, "code": 1, "errmsg": "rejected"}, {})
            for result in ({"ok": 0}, {"ok": 1, "writeErrors": [{"code": 1}]},
                           {"ok": 0, "code": 1, "errmsg": "bad", "writeConcernError": {}}):
                with self.assertRaises(Violation):
                    check(s.expect, result, {})

    def test_two_paths_to_a_namesake_role(self):
        p = q.Scenario(False)
        p.setup()
        g = p.graph
        info = g.row(q.ROOT).fields
        check(info["roles"], q.qualified([q.FIRST, q.BRANCH]), {})
        check(info["inheritedRoles"], q.qualified([q.SECOND, q.BRANCH, q.FIRST])[::-1], {})
        check(info["inheritedPrivileges"], q.privileges(q.DBS)[::-1], {})
        for term, value in ((info["inheritedRoles"], q.qualified([q.FIRST, q.BRANCH, q.FIRST])),
                            (info["roles"], q.qualified([q.SECOND, q.BRANCH])),
                            (info["inheritedPrivileges"], q.privileges([q.LEFT, q.LEFT])),
                            (info["inheritedPrivileges"], q.privileges([q.RIGHT]))):
            with self.assertRaises(Violation):
                check(term, value, {})
        g.remove({q.FIRST})
        self.assertEqual(g.direct, {q.ROOT, q.SECOND})
        self.assertEqual(g.parents[q.BRANCH], {q.SECOND})
        self.assertEqual(g.parents[q.ROOT], {q.BRANCH})

    def test_qualified_state_is_identical_on_both_paths(self):
        wire = [s for s in self.wire.steps if s.command in ("rolesInfo", "usersInfo")]
        calls = [s for s in self.client.steps if s.command in ("rolesInfo", "usersInfo")]
        self.assertEqual(len(wire), len(calls))
        for s, call in zip(wire, calls):
            self.assertTrue(same_pattern(s.request,
                           {**call.request["command"], "$db": call.request["database"]}))
            self.assertTrue(same_pattern(s.expect, call.expect.fields["reply"]))
        users = [s.expect.fields["users"][0] for s in wire if s.command == "usersInfo"]
        self.assertIsInstance(users[0].fields["userId"], Bind)
        self.assertEqual(len(users), 16)
        for user in users[1:]:
            self.assertEqual(user.fields["userId"], Ref(users[0].fields["userId"].name))
            self.assertIn("credentials", user.absent)
        counts = [s.expect.fields["n"].value for s in self.wire.steps if s.command == "dropAllRolesFromDatabase"]
        self.assertEqual(counts, [2, 0])

    def test_same_connection_uses_the_remaining_paths(self):
        reader = [s for s in self.client.steps if s.request.get("clientSlot") == 1]
        self.assertEqual(sum(s.command is None for s in reader), 1)
        masks = [q.DBS] * 7 + [(q.RIGHT,), q.DBS, q.DBS, (q.RIGHT,), (q.RIGHT,), q.DBS] + [(q.LEFT,)] * 3
        self.assertEqual(len(reader), 1 + len(masks) * 3)
        for idx, allowed in enumerate(masks):
            state, left, right = reader[1 + 3 * idx:4 + 3 * idx]
            self.assertIsInstance(state, ComparedCall)
            info, other = [s.fields["reply"].fields["authInfo"].fields for s in (state.expect, state.review.expect)]
            self.assertNotEqual(info["authenticatedUserRoles"], other["authenticatedUserRoles"])
            for result in (info, other):
                check(result["authenticatedUserPrivileges"], q.privileges(allowed), {})
            for db, s in zip(q.DBS, [left, right]):
                self.assertEqual((s.command, s.request["database"]), ("find", db))
                self.assertIs(s.expect.fields["success"], db in allowed)
                reply = s.expect.fields["reply"]
                if db in allowed:
                    row = {"_id": 1, "source": db}
                    check(reply.fields["cursor"].fields["firstBatch"], [row], {})
                    with self.assertRaises(Violation):
                        check(reply.fields["cursor"].fields["firstBatch"], [{**row, "source": "other"}], {})
                else:
                    check(reply, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
                    with self.assertRaises(Violation):
                        check(reply, {"ok": 0, "code": 31, "errmsg": "missing role"}, {})

    def test_only_registered_metadata_requests_are_admitted(self):
        rules = contract.rulebook()
        for plan, layer in ((self.client, "client"), (self.wire, "wire")):
            i = next(i for i, s in enumerate(plan.steps) if s.command == "usersInfo")
            step = plan.steps[i]
            cmd = step.request.get("command", step.request)
            for field, value in (("showCredentials", True), ("usersInfo", 1), ("showPrivileges", 1)):
                bad = {**cmd, field: value}
                payload = {**step.request, "command": bad} if layer == "client" else bad
                steps = (*plan.steps[:i], replace(step, request=payload), *plan.steps[i + 1:])
                with self.assertRaisesRegex(ValueError, "qualified role schedule"):
                    contract.validate([replace(plan, steps=steps)], rules, layer)
