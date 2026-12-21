from dataclasses import replace
from pathlib import Path
import tempfile
import unittest

import contract
import driver
from mongo80 import replica, session_access as access
from mongo80.terms import Long, Violation, check
import run
import transport


class SessionAccessTests(unittest.TestCase):
    def setUp(self):
        self.plans = {p.name.removeprefix("driver-owner-"): p for p in access.clients()}

    def test_private_members_have_scoped_credentials_and_a_primary_barrier(self):
        init, *cases = contract.compile_plans("session-access")
        self.assertEqual(init, replica.secure_bootstrap())
        self.assertEqual([s.command for s in init.steps], ["replSetInitiate", "hello"])
        self.assertIsNotNone(init.steps[1].pending)
        self.assertEqual(cases, list(self.plans.values()))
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
        self.assertEqual(len(self.plans), 11)
        for name, plan in self.plans.items():
            closed = [s.request["clientSlot"] for s in plan.steps if "client.owner_closed" in s.rules]
            active = {s.request["clientSlot"] for s in plan.steps
                      if {"client.owner_continues", "client.pattern_survives"}.intersection(s.rules)}
            expected = {"direct": [1], "users-allowed": [1], "roles-allowed": [2],
                        "users-both": [1, 2], "roles-both": [1, 2]}.get(name, [])
            self.assertEqual(closed, expected)
            self.assertEqual(active, {1, 2} - set(expected))
            kill, = (s for s in plan.steps if s.command in (access.PATTERN, access.DIRECT))
            self.assertNotIn("clientSlot", kill.request)
            self.assertEqual(kill.expect.fields["success"], "-no-" not in name)
            if "-no-" in name:
                reply = kill.expect.fields["reply"]
                check(reply, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
                with self.assertRaises(Violation):
                    check(reply, {"ok": 1}, {})

    def test_unaffected_cursor_rejects_handle_substitution_and_unrelated_failures(self):
        plan = self.plans["users-allowed"]
        advance, = (s for s in plan.steps if "client.pattern_survives" in s.rules)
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
