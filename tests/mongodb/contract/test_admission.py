"""Admission checks include the state after each failed operation."""

from dataclasses import replace
import unittest

import contract
import matrix
from mongo80 import admission
from mongo80.terms import Bind, Kind, Ref, Violation, check


def error(code, name):
    return {"ok": 0, "code": code, "codeName": name, "errmsg": "rejected"}


class AdmissionTests(unittest.TestCase):
    def test_missing_object_numbers_and_wrong_error_layer(self):
        for plan, key, code, name in [(admission.roles(), "role.missing", 31, "RoleNotFound"),
                                      (admission.users(), "user.missing", 11, "UserNotFound"),
                                      (admission.anonymous(), "access.remove", 13, "Unauthorized")]:
            for step in [s for s in plan.steps if key in s.rules]:
                reply = error(code, name)
                check(step.expect, reply, {})
                for fields in [{"code": 2}, {"codeName": "Other"}, {"writeErrors": []},
                               {"writeConcernError": {}}, {"ok": 1}]:
                    with self.assertRaises(Violation):
                        check(step.expect, {**reply, **fields}, {})

    def test_unchanged_role_graph_after_cycles_and_noops(self):
        plan = admission.roles()
        listings = [s.expect.fields["roles"].members for s in plan.steps if s.command == "rolesInfo"]
        self.assertEqual(len(listings[0]), 3)
        self.assertEqual(listings[-1], [])
        self.assertTrue(all(row == listings[0] for row in listings[:-1]))
        self.assertEqual(sum("role.cycle" in s.rules for s in plan.steps), 6)
        self.assertEqual(sum("role.noop" in s.rules for s in plan.steps), 3)
        self.assertEqual(sum(s.command == "rolesInfo" for s in plan.steps),
                         2 + sum(matrix.outcome(s.expect) == "error" or "role.noop" in s.rules
                                 for s in plan.steps))

    def test_user_identity_inherited_grants_and_metadata_survive(self):
        steps = admission.users().steps
        initial, *rest = [s.expect.fields["users"][0].fields for s in steps
                          if s.command == "usersInfo" and s.request["usersInfo"] == "owner"]
        self.assertIsInstance(initial["userId"], Bind)
        self.assertEqual(initial["userId"].kind, Kind.UUID)
        self.assertEqual(len(initial["roles"].members), 1)
        self.assertEqual(len(initial["inheritedRoles"].members), 2)
        self.assertEqual(len(initial["inheritedPrivileges"].grants), 2)
        self.assertEqual(len(rest), 13)
        for user in rest:
            self.assertEqual(user, {**initial, "userId": Ref(initial["userId"].name)})

    def test_conversion_requires_a_namespace_error_and_unchanged_collection(self):
        plan = admission.invalid_name()
        bad = [s for s in plan.steps if "capped.namespace" in s.rules]
        self.assertEqual([s.request[s.command] for s in bad], ["", "\0", "a\0b"])
        self.assertEqual([s.expect.fields["capped"] for s in plan.steps if s.command == "collStats"],
                         [False] * 4 + [True])
        for step in bad:
            check(step.expect, error(26, "NamespaceNotFound"), {})
            check(step.expect, error(73, "InvalidNamespace"), {})
            for wrong in (error(73, "NamespaceNotFound"), error(2, "BadValue"), {"ok": 1}):
                with self.assertRaises(Violation):
                    check(step.expect, wrong, {})

    def test_resharding_rejections_do_not_move_start_or_end_the_operation(self):
        commands = set()
        for plan in admission.campaigns():
            i, = (i for i, s in enumerate(plan.steps) if s.start_before)
            completion = plan.steps[i]
            start = i - completion.start_before
            self.assertIsNotNone(plan.steps[start].pending)
            for position, control in [(start - 2, completion), (i - 3, plan.steps[i - 1])]:
                commands.add(control.command)
                api, concern = plan.steps[position:position + 2]
                for step, flags, code in [(api, {"apiVersion": "1", "apiStrict": True}, 323),
                                          (concern, {"writeConcern": {"w": 1}}, 72)]:
                    self.assertEqual(step.request, {**control.request, **flags})
                    self.assertEqual(step.expect.fields["code"].value, code)
                    self.assertEqual(step.start_before, 0)
            changed = replace(plan.steps[start - 2], request={"dropDatabase": 1, "$db": "forbidden"})
            damaged = (*plan.steps[:start - 2], changed, *plan.steps[start - 1:])
            with self.assertRaises(ValueError):
                contract.validate([replace(plan, steps=damaged)], contract.rulebook())
        self.assertEqual(commands, set("abortMoveCollection abortUnshardCollection abortReshardCollection "
                                       "commitReshardCollection moveCollection unshardCollection reshardCollection".split()))
