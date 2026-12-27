from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import runner_sessions as model
from mongo80.terms import Binary, Bind, Long, Ref, Violation, check


class RunnerSessions(unittest.TestCase):
    def test_clean_explicit_and_implicit_sessions_are_reused(self):
        for i in (0, 1):
            plan = model.program(i)
            active = plan.steps[2].expect.fields["lsid"]["id"]
            write, read = [s for s in plan.steps[1:-1] if s.command]
            insert, find = [s.expect.fields["events"][0]["command"].fields for s in (write, read)]
            owner = insert["lsid"]["id"]
            if i == 0:
                self.assertEqual(owner, Ref(active.name))
                self.assertTrue(write.request["useSession"])
            else:
                self.assertIsInstance(owner, Bind)
                self.assertTrue(owner.fresh)
                self.assertNotEqual(owner.name, active.name)
                self.assertNotIn("useSession", write.request)
            self.assertNotIn("useSession", read.request)
            self.assertEqual(find["lsid"]["id"], Ref(owner.name))

    def test_successful_retry_cannot_clean_a_dirty_session(self):
        plan = model.program(2)
        lease = plan.steps[2].expect.fields["lsid"]["id"]
        dirty = [s.expect.fields["value"] for s in plan.steps if s.request["api"].endswith("session_get_dirty")]
        self.assertEqual(dirty, [False, True, True])
        first, second, read = [s for s in plan.steps[1:-1] if s.command]
        self.assertEqual(first.expect.fields["interruptedCommand"], "insert")
        events = first.expect.fields["events"] + second.expect.fields["events"]
        shapes = [e["command"].fields for e in events]
        self.assertEqual([s["txnNumber"] for s in shapes], [Long(1), Long(1), Long(2)])
        self.assertTrue(all(s["lsid"]["id"] == Ref(lease.name) for s in shapes))
        clean = read.expect.fields["events"][0]["command"].fields["lsid"]["id"]
        old = Binary(bytes.fromhex("11223344556647888990aabbccddeeff"), 4)
        new = Binary(bytes.fromhex("21223344556647888990aabbccddeeff"), 4)
        env = {}
        check(lease, old, env)
        with self.assertRaises(Violation):
            check(clean, old, dict(env))
        check(clean, new, env)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": n} for n in (1, 2, 3)])

    def test_application_client_may_not_include_setup_or_readback(self):
        plan = model.histories()[2]
        for bad in (replace(plan, steps=plan.steps[1:]), replace(plan, steps=plan.steps[:-1]),
                    replace(plan, retry_writes=False)):
            with self.assertRaisesRegex(ValueError, "runner session lifetime"):
                contract.validate([bad], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "session lifetime"):
                driver.observe(None, 1, bad)
