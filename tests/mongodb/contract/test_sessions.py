from dataclasses import replace
import unittest

import contract
from mongo80 import replica, session_store
from mongo80.session_client import SessionClient
from mongo80.sessions import ANONYMOUS, PATTERNS, Sessions, UNUSED
from mongo80.terms import Binary, Kind, Long, Ref, Unsupported, Violation, check, resolve
import run


class SessionTests(unittest.TestCase):
    def test_driver_uuid_has_version_and_variant_bits(self):
        check(Kind.UUID4, UNUSED, {})
        for index, byte in ((6, 0x30), (8, 0xc0)):
            data = bytearray(UNUSED.data)
            data[index] = byte
            wrong = Binary(bytes(data), 4)
            check(Kind.UUID, wrong, {})
            with self.assertRaises(Violation):
                check(Kind.UUID4, wrong, {})

    def test_explicit_and_implicit_session_identity_spans_a_cursor(self):
        other = Binary(UNUSED.data[:15] + b"\x01", 4)
        for explicit in (False, True):
            c = SessionClient("cursor")
            env = {}
            if explicit:
                c.start()
                check(c.calls[-1].expect, {"success": True, "events": [],
                                           "lsid": {"id": UNUSED}}, env)
            c.insert([{"_id": i} for i in range(3)], many=True)
            c.find({}, sort={"_id": 1}, batchSize=2)
            first, more = [e["command"] for e in c.calls[-1].expect.fields["events"]]
            event = {"find": c.collection, "sort": {"_id": 1}, "filter": {}, "batchSize": 2,
                     "lsid": {"id": UNUSED}}
            with self.assertRaises(Violation):
                check(first, {**event, "txnNumber": Long(1)}, env)
            check(first, event, env)
            continuation = {"getMore": Long(8), "collection": c.collection, "batchSize": Long(2)}
            for extra in ({}, {"lsid": {"id": other}}):
                with self.assertRaises(Violation):
                    check(more, {**continuation, **extra}, env)
            check(more, {**continuation, "lsid": {"id": UNUSED}}, env)

    def test_local_session_validation_has_no_events_or_effects(self):
        c = SessionClient("local")
        c.start(causalConsistency=True, snapshot=True)
        self.assertIsNone(c.active)
        c.start()
        c.invalid_write()
        self.assertEqual(c.data, {})
        self.assertEqual(c.calls[-1].expect.fields["events"], [])
        with self.assertRaises(Unsupported):
            c.finish()
        c.end()
        with self.assertRaises(Unsupported):
            c.invalid_write()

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

    def test_empty_array_means_every_session_for_both_commands(self):
        for command in ("killAllSessions", "killAllSessionsByPattern"):
            m = Sessions("test")
            a, b = m.start(), m.start()
            m.terminate_all(command)
            self.assertEqual({a, b}, m.killed)
            self.assertEqual(set(), m.active)
            self.assertEqual([], m.finish().steps[-1].request[command])

    def test_patterns_select_the_union_and_cannot_revive_a_cursor(self):
        plan = next(h for h in contract.compile_plans("sessions") if h.name == "sessions-full_patterns")
        operation, = [s for s in plan.steps if s.command == "killAllSessionsByPattern"]
        self.assertEqual(ANONYMOUS.data.hex(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        self.assertEqual(ANONYMOUS.subtype, 0)
        self.assertEqual([s["lsid"]["uid"] for s in operation.request[PATTERNS]], [ANONYMOUS] * 3)
        self.assertEqual([Ref("session3", Kind.UUID), UNUSED, Ref("session1", Kind.UUID)],
                         [p["lsid"]["id"] for p in operation.request[operation.command]])
        first, second, third = [s for s in plan.steps if s.command == "getMore"]
        for step in (first, third):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "cursor": {"id": Long(0), "nextBatch": []}}, {})
        with self.assertRaises(Violation):
            check(second.expect, {"ok": 0, "code": 43}, {})
        self.assertIn("session.owner", second.rules)
        self.assertNotIn("session.reuse", second.rules)

    def test_uuid_alone_fails_without_removing_any_cursor(self):
        plans = {h.name: h for h in contract.compile_plans("sessions")}
        wire = plans["sessions-uuid_patterns"]
        missing, = [s for s in wire.steps if s.command == PATTERNS]
        for entry in missing.request[PATTERNS]:
            self.assertEqual(set(entry["lsid"]), {"id"})
        rejected = {"ok": 0, "code": 40414, "errmsg": "field missing"}
        check(missing.expect, rejected, {})
        check(missing.review.expect, {"ok": 1}, {})
        for wrong in ({"ok": 1}, {**rejected, "code": 2}):
            with self.assertRaises(Violation):
                check(missing.expect, wrong, {})
        cursors = [s for s in wire.steps if s.command == "getMore"]
        self.assertEqual([bool(s.review) for s in cursors], [True, False, True])
        for step in cursors:
            self.assertIn("session.owner", step.rules)
            self.assertNotIn("session.reuse", step.rules)
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": 43, "errmsg": "lost"}, {})
        bad, good = plans["driver-session-uuid"].steps
        self.assertEqual(bad.request["command"][PATTERNS], [{"lsid": {"id": UNUSED}}])
        self.assertEqual(good.request["command"][PATTERNS], [{"lsid": {"id": UNUSED, "uid": ANONYMOUS}}])
        self.assertIs(bad.expect.fields["success"], False)
        self.assertIs(bad.review.expect.fields["success"], True)
        check(bad.expect.fields["reply"], rejected, {})
        with self.assertRaises(Violation):
            check(good.expect.fields["reply"], rejected, {})

    def test_uuid_pattern_never_defaults_to_all_on_invalid_input(self):
        m = Sessions("test")
        a = m.start()
        with self.assertRaises(Unsupported):
            m.terminate_all("killAllSessions", a)
        with self.assertRaises(Unsupported):
            m.terminate_all("killAllSessionsByPattern", Ref("unknown"))
        self.assertEqual({a}, m.active)

    def test_session_termination_gets_private_replica_bootstrap(self):
        deployments = list(run.deployments(run.selected("sessions", None)))
        isolated = [group for _, group in deployments if any(
            s.command in ("killAllSessions", "killAllSessionsByPattern") for p in group for s in p.steps)]
        self.assertEqual(7, len(isolated))
        for setup, case in isolated:
            if case.name == "sessions-uid":
                self.assertEqual(setup, session_store.bootstrap())
                self.assertEqual(case.profile, replica.STORE)
                self.assertTrue(any(s.pending and "session.sync" in s.rules for s in setup.steps))
            else:
                self.assertEqual("replica-init", setup.name)
            self.assertNotEqual(setup.name, case.name)

    def test_cached_owner_is_typed_and_shared(self):
        plan = next(h for h in contract.compile_plans("sessions") if h.name == "sessions-uid")
        self.assertEqual(run.selected("sessions", plan.name), [session_store.bootstrap(), plan])
        with self.assertRaisesRegex(ValueError, "session store schedule"):
            contract.validate([replace(plan, profile="replica")], contract.rulebook())
        first, second, third = [s for s in plan.steps if "session.cached" in s.rules]
        env = {"session" + str(i): Binary(UNUSED.data[:15] + bytes([i]), 4) for i in (1, 2, 3)}
        owner = Binary(b"a" * 32, 0)

        def row(s, uid):
            batch = [{"_id": {"id": env[s], "uid": uid}}]
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate", "firstBatch": batch}}

        check(first.expect, row("session1", owner), env)
        with self.assertRaises(Violation):
            check(second.expect, {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate",
                                                     "firstBatch": []}}, env)
        with self.assertRaises(Violation):
            check(second.expect, row("session2", Binary(b"b" * 32, 0)), env)
        check(second.expect, row("session2", owner), env)
        check(third.expect, row("session3", owner), env)
        kill, = [s for s in plan.steps if "session.uid" in s.rules]
        self.assertEqual([{"uid": owner}], resolve(kill.request[kill.command], env))
