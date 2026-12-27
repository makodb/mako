from dataclasses import replace
from pathlib import Path
import tempfile
import unittest

import contract
import driver
from mongo80 import replica, session_access as access
from mongo80.terms import Binary, Long, Millis, Violation, check
import run
import transport


class SessionAccessTests(unittest.TestCase):
    def setUp(self):
        self.plans = {p.name.removeprefix("driver-owner-"): p for p in access.clients()}

    def test_session_inventory_binds_owner_from_required_cursor_only(self):
        local = [s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                 for s in access.inventory().steps if "client.session_self" in s.rules]
        own, repeat, other, _ = local
        env = {"session1": Binary(bytes([1]) * 16, 4), "session2": Binary(bytes([2]) * 16, 4)}

        def row(i, owner):
            return {"_id": {"id": Binary(bytes([i]) * 16, 4), "uid": Binary(bytes([owner]) * 32)},
                    "lastUse": Millis(22)}

        for wrong in ([row(2, 2)], [row(1, 1), row(2, 2)], [row(1, 1), row(1, 1)], [row(1, 1), {}]):
            with self.assertRaises(Violation):
                check(own, wrong, env)
            self.assertNotIn("owner1", env)
        check(own, [row(3, 1), row(1, 1)], env)
        check(repeat, [row(1, 1)], env)
        with self.assertRaises(Violation):
            check(repeat, [row(1, 3)], env)
        with self.assertRaises(Violation):
            check(other, [row(2, 1)], env)
        check(other, [row(2, 2)], env)
        named, _, both, nowhere, everyone = [s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                                             for s in access.inventory().steps if "client.session_observer" in s.rules]
        self.assertEqual(nowhere, [])
        with self.assertRaises(Violation):
            check(named, [row(1, 1), row(2, 2)], env)
        with self.assertRaises(Violation):
            check(both, [row(2, 2)], env)
        check(both, [row(2, 2), row(1, 1)], env)
        check(everyone, [row(3, 3), row(1, 1), row(2, 2)], env)

    def test_denied_selectors_are_checked_on_local_and_stored_lists(self):
        steps = [s for s in access.inventory().steps if "client.session_forbidden" in s.rules]
        self.assertEqual(len(steps), 8)
        for slot in (1, 2):
            requests = [s.request for s in steps if s.request["clientSlot"] == slot]
            self.assertEqual([s["database"] for s in requests], ["admin", "admin", "config", "config"])
        for step in steps:
            self.assertFalse(step.expect.fields["success"])
            with self.assertRaises(Violation):
                check(step.expect.fields["reply"], {"ok": 1}, {})

    def test_private_members_have_scoped_credentials_and_a_primary_barrier(self):
        init, *cases = contract.compile_plans("session-access")
        self.assertEqual(init, replica.secure_bootstrap())
        self.assertEqual([s.command for s in init.steps], ["replSetInitiate", "hello"])
        self.assertIsNotNone(init.steps[1].pending)
        self.assertEqual(cases, [*self.plans.values(), access.inventory()])
        self.assertEqual(list(run.deployments([init, *cases])), [(replica.SECURE, [init, p]) for p in cases])
        self.assertEqual(run.selected("client", cases[0].name), [init, cases[0]])
        with self.assertRaisesRegex(ValueError, "bootstrap"):
            list(run.deployments(cases))
        with self.assertRaisesRegex(ValueError, "TLS configuration"):
            driver.invoke(None, 1234, cases[0])
        with tempfile.TemporaryDirectory() as tmp:
            args = transport.arguments(Path(tmp), member_key=True)
            key = args[args.index("--keyFile") + 1]
            self.assertTrue(key.is_file())
            self.assertFalse(key.stat().st_mode & 0o077)
            self.assertNotIn(key.read_text(), repr(args))

    def test_reject_invalid_or_unbound_slots_and_cross_profile_reuse(self):
        plan = self.plans["direct"]
        index = next(i for i, s in enumerate(plan.steps) if "clientSlot" in s.request)
        req = plan.steps[index]
        for profile, slot in [(replica.SECURE, True), (replica.SECURE, 3), ("secure", 1)]:
            bad = replace(req, request={**req.request, "clientSlot": slot})
            steps = (*plan.steps[:index], bad)
            with self.assertRaisesRegex(ValueError, "client slot"):
                contract.validate([replace(plan, steps=steps, profile=profile)], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "client slot"):
            contract.validate([replace(plan, steps=(plan.steps[index + 1],))], contract.rulebook(), "client")

    def test_owner_and_role_membership_include_authentication_database(self):
        self.assertEqual(len(self.plans), 13)
        for name, plan in self.plans.items():
            closed = {s.request["clientSlot"] for s in plan.steps if "client.owner_closed" in s.rules}
            active = {s.request["clientSlot"] for s in plan.steps if "client.owner_continues" in s.rules}
            contexts = name.startswith(("users-", "roles-")) and "-no-" not in name
            expected = {1, 2} if contexts else {"direct": {1}, "uid": {2}}.get(name, set())
            self.assertEqual(closed, expected)
            self.assertEqual(active, {1, 2} - set(expected))
            compared = {s.request["clientSlot"] for s in plan.steps if getattr(s, "review", None)}
            self.assertEqual(compared, {"users-allowed": {2}, "roles-allowed": {1},
                                        "users-different-db": {1, 2}, "roles-different-db": {1, 2}}.get(name, set()))
            kill, = (s for s in plan.steps if s.command in (access.PATTERN, access.DIRECT))
            self.assertNotIn("clientSlot", kill.request)
            self.assertEqual(kill.expect.fields["success"], "-no-" not in name)
            if "-no-" in name:
                reply = kill.expect.fields["reply"]
                check(reply, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
                with self.assertRaises(Violation):
                    check(reply, {"ok": 1}, {})

    def test_uid_carries_the_owning_database_as_part_of_the_identity(self):
        def uid(label):
            kill, = [s for s in self.plans[label].steps if s.command == access.PATTERN]
            value = kill.request["command"][access.PATTERN][0]["uid"]
            self.assertEqual((value.subtype, len(value.data)), (0, 32))
            return value

        self.assertNotEqual(uid("uid"), uid("uid-other-db"))

    def test_pattern_rejects_handle_substitution_and_unrelated_failures(self):
        plan = self.plans["users-allowed"]
        advance, = (s for s in plan.steps if getattr(s, "review", None))
        self.assertEqual(advance.review.rule, "client.pattern_survives")
        check(advance.review.expect, {"advanced": True, "row": {"_id": 2}}, {})
        with self.assertRaises(Violation):
            check(advance.review.expect, {"advanced": False}, {})
        cmd = advance.expect.fields["events"][0]["command"]
        env = {"session2": 42, "cursor2": Long(11)}
        actual = {"lsid": {"id": 42}, "getMore": Long(11), "collection": "reports", "batchSize": Long(1)}
        check(cmd, actual, env)
        for wrong in ({"getMore": Long(12)}, {"lsid": {"id": 43}}, {"txnNumber": Long(3)}):
            with self.assertRaises(Violation):
                check(cmd, {**actual, **wrong}, env)
        killed = plan.steps[-1].expect
        error = {"events": [], "failed": True, "message": "closed"}
        reply = {"ok": 0, "code": 43, "errmsg": "closed"}
        check(killed, {**error, "reply": reply}, {})
        for bad in (error, {**error, "reply": {**reply, "code": 13}}, {"events": [], "failed": False}):
            with self.assertRaises(Violation):
                check(killed, bad, {})
