"""Reevaluate current grants between one-row batches without reopening either client."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import cursor_roles as cr, replica, secure
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class CursorRoleTests(unittest.TestCase):
    def test_effective_action_controls_getmore_and_new_find(self):
        loses = {"membership", "parent", "privilege", "replace"}
        for case in cr.CASES:
            plan = cr.Membership().finish(case)
            opens = [s for s in plan.steps if s.request["api"] == secure.OPEN]
            self.assertEqual([s.request.get("clientSlot", 0) for s in opens], [0, 1, 2])
            for slot in (1, 2):
                keep = case not in loses or slot == 2
                steps = [s for s in plan.steps if s.request.get("clientSlot") == slot]
                more, error, state, read = steps[-4:]
                self.assertEqual(more.command, "getMore")
                self.assertEqual(state.command, "connectionStatus")
                self.assertEqual(read.command, "find")
                self.assertIs(read.expect.fields["success"], keep)
                self.assertIs(more.expect.fields["advanced"], keep)
                self.assertIs(error.expect.fields["failed"], not keep)
                if keep:
                    self.assertEqual(more.expect.fields["row"], {"_id": 2})
                    check(error.expect, {"events": [], "failed": False}, {})
                else:
                    self.assertIn("row", more.expect.absent)
                    check(error.expect, {"events": [], "failed": True, "message": "denied",
                                         "reply": {"ok": 0, "code": 13, "errmsg": "denied"}}, {})
                with self.assertRaises(Violation):
                    check(error.expect, {"events": [], "failed": True, "message": "closed",
                                         "reply": {"ok": 0, "code": 43, "errmsg": "closed"}}, {})

    def test_wrong_namespace_or_session_cannot_satisfy_a_denial(self):
        cursors = cr.Membership().finish("parent")
        step, = [s for s in cursors.steps if "client.cursor_role_lost" in s.rules]
        event, = step.expect.fields["events"]
        owner_id = bytes.fromhex("00112233445546778899aabbccddeeff")
        session = Binary(owner_id, 4)
        env = {"cursor1": Long(21), "session1": session}
        command = {"getMore": Long(21), "collection": "reports", "batchSize": Long(1), "lsid": {"id": session}}
        check(event["command"], command, env)
        for field, value in (("getMore", Long(22)), ("collection", "other"), ("batchSize", 1),
                             ("lsid", {"id": Binary(bytes(16), 4)})):
            with self.assertRaises(Violation):
                check(event["command"], {**command, field: value}, env)

    def test_replace_moves_only_the_derived_grant(self):
        p = cr.Membership().finish("replace")
        one, two = [s for s in p.steps if "client.cursor_role_state" in s.rules][-2:]
        for step, expected in ((one, {("different", "find"), ("reports", "insert")}),
                               (two, {("reports", "find")})):
            info = step.expect.fields["reply"].fields["authInfo"]
            self.assertEqual(set(info.fields["authenticatedUserPrivileges"].grants), expected)
        actor = cr.Membership()
        with self.assertRaises(Unsupported):
            actor.change("unknown")

    def test_connection_roles_and_direct_roles_share_the_same_effective_grants(self):
        plan = cr.Membership().finish("parent")
        states = [s for s in plan.steps if "client.cursor_role_state" in s.rules]
        first, _, lost, _ = states
        self.assertEqual(sum(hasattr(s, "review") for s in states), 1)
        self.assertEqual(first.review.rule, "client.cursor_role_direct")
        self.assertFalse(hasattr(lost, "review"))
        def info(pattern):
            return pattern.fields["reply"].fields["authInfo"].fields
        complete, direct = info(first.expect), info(first.review.expect)
        self.assertEqual({r["role"] for r in complete["authenticatedUserRoles"].members}, {"derived", "source"})
        self.assertEqual([r["role"] for r in direct["authenticatedUserRoles"].members], ["derived"])
        self.assertEqual(complete["authenticatedUserPrivileges"], direct["authenticatedUserPrivileges"])
        self.assertEqual(first.review.expect.fields["events"], first.expect.fields["events"])
        self.assertEqual(info(lost.expect)["authenticatedUserRoles"], direct["authenticatedUserRoles"])
        self.assertNotEqual(info(lost.expect)["authenticatedUserPrivileges"], direct["authenticatedUserPrivileges"])
        reads = [s for s in plan.steps if s.command == "usersInfo"]
        self.assertEqual(len(reads), 4)
        self.assertTrue(all(s.request["command"]["showCredentials"] is False for s in reads))

    def test_role_reads_are_limited_to_exact_noncredential_schedules(self):
        p = cr.Membership().finish("membership")
        i = next(i for i, s in enumerate(p.steps) if s.command == "usersInfo")
        step = p.steps[i]
        for field, value in (("showCredentials", True), ("showCredentials", 0), ("usersInfo", 1)):
            command = {**step.request["command"], field: value}
            changed = replace(step, request={**step.request, "command": command})
            bad = replace(p, steps=(*p.steps[:i], changed, *p.steps[i + 1:]))
            with self.assertRaisesRegex(ValueError, "cursor role schedule"):
                contract.validate([bad], contract.rulebook(), "client")

    def test_each_history_starts_an_isolated_primary(self):
        deployments = list(run.deployments(run.selected(cr.SUITE, None)))
        self.assertEqual(len(deployments), len(cr.CASES))
        for profile, (setup, case) in deployments:
            self.assertEqual((profile, setup.name), (replica.SECURE, replica.SECURE_INIT))
            self.assertEqual(case.profile, profile)
            self.assertEqual(sum(s.command == "getMore" for s in case.steps), 2)
