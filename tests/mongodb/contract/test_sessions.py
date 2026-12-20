from dataclasses import replace
import unittest

import contract
from mongo80.sessions import Sessions
from mongo80.terms import Binary, Long, Ref, Unsupported, Violation, check, resolve
import run


class SessionTests(unittest.TestCase):
    def test_distinct_uuid_bindings_are_local_and_atomic(self):
        steps = contract.compile_plans("sessions")[0].steps
        env = {}
        data = bytes(range(16))
        first, second = Binary(data, 4), Binary(data[::-1], 4)
        reply = {"ok": 1, "timeoutMinutes": 30}
        for bad in (Binary(data, 3), Binary(data), Binary(data[:15], 4), "uuid", {}):
            with self.assertRaises(Violation):
                check(steps[0].expect, {**reply, "id": {"id": bad}}, env)
        with self.assertRaises(Violation):
            check(steps[0].expect, {"ok": 1, "id": {"id": first}, "timeoutMinutes": 0}, env)
        self.assertEqual({}, env)
        check(steps[0].expect, {**reply, "id": {"id": first}}, env)
        with self.assertRaisesRegex(Violation, "fresh handle"):
            check(steps[1].expect, {**reply, "id": {"id": first}}, env)
        check(steps[1].expect, {**reply, "id": {"id": second}}, env)
        self.assertEqual({"id": first}, resolve(steps[2].request, env)["lsid"])
        self.assertEqual([{"id": first}, {"id": second}], resolve(steps[3].request, env)["refreshSessions"])

    def test_mismatch_rejects_success_and_releases_the_original_cursor(self):
        plan = next(h for h in contract.compile_plans("sessions") if h.name == "sessions-ownership")
        mismatches = [i for i, s in enumerate(plan.steps) if "session.owner" in s.rules]
        self.assertEqual(len(mismatches), 3)
        for i in mismatches:
            create, more, close = plan.steps[i - 1:i + 2]
            self.assertNotEqual(create.request.get("lsid"), more.request.get("lsid"))
            self.assertEqual(create.request.get("lsid"), close.request.get("lsid"))
            self.assertEqual([more.request["getMore"]], close.request["cursors"])
            with self.assertRaises(Violation):
                check(more.expect, {"ok": 1, "cursor": {"id": Long(0), "nextBatch": []}}, {})

    def test_termination_closes_only_its_cursors(self):
        m = Sessions("test")
        a, b = m.start(), m.start()
        read = {"find": m.collection, "sort": {"_id": 1}, "batchSize": 0}
        m.issue({"insert": m.collection, "documents": [{"_id": 1}]})
        first, second = m.issue(read, a), m.issue(read, b)
        m.manage("killSessions", a)
        self.assertEqual(m.owners, {second: b})
        self.assertIn(first.name, m.model.state.closed)
        self.assertIn(second.name, m.model.state.live)
        with self.assertRaises(Unsupported):
            m.finish()
        with self.assertRaises(Unsupported):
            m.manage("endSessions", b)
        with self.assertRaises(Unsupported):
            m.issue(read, Ref("foreign"))
        with self.assertRaises(Unsupported):
            m.manage("killSessions")

    def test_filtered_run_adds_setup_and_never_accepts_an_unknown_name(self):
        plans = run.selected("sessions", "sessions-ownership")
        self.assertEqual(["replica-init", "sessions-ownership"], [p.name for p in plans])
        with self.assertRaises(ValueError):
            run.selected("sessions", "missing")
        with self.assertRaisesRegex(ValueError, "unknown deployment"):
            contract.validate([replace(plans[0], profile="auto")], contract.rulebook())
