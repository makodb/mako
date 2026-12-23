import unittest

import contract
import run
from mongo80 import maintenance as m
from mongo80.terms import Long, Unsupported, Violation, check


class MaintenanceTests(unittest.TestCase):
    def test_foreground_counters_are_disjoint_nonnegative_integers(self):
        for dry, key in ((True, "estimatedBytesFreed"), (False, "bytesFreed")):
            other = "bytesFreed" if dry else "estimatedBytesFreed"
            for good in (0, Long(1 << 32)):
                check(m.freed(dry), {"ok": 1, key: good}, {})
            for bad in ({}, {key: False}, {key: -1}, {key: 1.5}, {other: 3}, {key: 0, other: 0}):
                with self.assertRaises(Violation):
                    check(m.freed(dry), {"ok": 1, **bad}, {})

    def test_topology_and_rebuild_constraints(self):
        for profile in ("replica", "router"):
            h = m.topology(profile)
            self.assertEqual(h.profile, profile)
            for step in h.steps:
                if step.command not in {"compact", "reIndex", "autoCompact"}:
                    continue
                if step.command == "compact" and profile == "replica" and step.request.get("force"):
                    check(step.expect, {"ok": 1, "bytesFreed": 0}, {})
                else:
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "bytesFreed": 0}, {})
        plan = m.foreground()
        inventories = [s for s in plan.steps if s.command == "listIndexes"]
        self.assertGreaterEqual(len(inventories), 3)
        for observation in inventories:
            cursor = observation.expect.fields["cursor"]
            with self.assertRaises(Violation):
                check(cursor.fields["firstBatch"], [], {})
        duplicate = plan.steps[-2]
        self.assertEqual(duplicate.command, "insert")
        with self.assertRaises(Violation):
            check(duplicate.expect, {"ok": 1, "n": 1}, {})

    def test_running_configuration_is_retained_on_error_and_cleared_on_restart(self):
        state = m.Background("offline")
        with self.assertRaises(Unsupported):
            state.stop()
        state.start()
        state.start(once=True)
        self.assertTrue(state.active)
        with self.assertRaises(Violation):
            check(state.model.steps[-1].expect, {"ok": 1}, {})
        with self.assertRaises(Unsupported):
            state.finish()
        state.reopen()
        self.assertTrue(state.model.steps[-2].reopen_before)
        self.assertIn("maint.reset", state.model.steps[-1].rules)
        check(state.model.steps[-1].expect, {"ok": 1}, {})
        state.stop()
        self.assertFalse(state.active)
        state.finish()

    def test_restart_can_wait_only_on_busy_and_must_succeed(self):
        self.assertNotIn("mandatoryReview", contract.rulebook()["maint.restart"])
        for reopen in (False, True):
            history = m.background(reopen=reopen)
            restarts = [s for s in history.steps if "maint.restart" in s.rules]
            restart, = restarts
            self.assertIn("maint.stop", history.steps[history.steps.index(restart) - 1].rules)
            self.assertIn("maint.start", restart.rules)
            self.assertNotIn("maint.reset", restart.rules)
            check(restart.pending, {"ok": 0, "code": 314, "errmsg": "busy"}, {})
            with self.assertRaises(Violation):
                check(restart.pending, {"ok": 0, "code": 2, "errmsg": "bad value"}, {})
            self.assertIsNone(restart.review)
            check(restart.expect, {"ok": 1}, {})
            with self.assertRaises(Violation):
                check(restart.expect, {"ok": 0, "code": 314, "errmsg": "busy"}, {})

    def test_immediate_stop_is_distinct_from_restarting(self):
        self.assertNotIn("mandatoryReview", contract.rulebook()["maint.immediate_stop"])
        for reopen in (False, True):
            history = m.background(reopen=reopen)
            immediate = []
            for previous, current in zip(history.steps, history.steps[1:]):
                if "maint.stop" not in current.rules:
                    continue
                self.assertEqual("maint.start" in previous.rules, "maint.immediate_stop" in current.rules)
                if "maint.immediate_stop" in current.rules:
                    immediate.append(current)
                    self.assertIs(current.request["autoCompact"], False)
                    check(current.pending, {"ok": 0, "code": 314, "errmsg": "busy"}, {})
                    with self.assertRaises(Violation):
                        check(current.pending, {"ok": 0, "code": 314}, {})
                    self.assertIsNone(current.review)
                    self.assertNotIn("maint.restart", current.rules)
                    check(current.expect, {"ok": 1}, {})
                    with self.assertRaises(Violation):
                        check(current.expect, {"ok": 0, "code": 314, "errmsg": "busy"}, {})
            self.assertEqual(len(immediate), 2 if reopen else 1)
        self.assertFalse(any(step.pending for step in m.background(driver=True).steps))

    def test_background_tasks_are_process_local(self):
        plans = run.selected("maintenance", None)
        private = [g for profile, g in run.deployments(plans) if profile == "standalone"
                   and any(s.command == "autoCompact" for h in g for s in h.steps)]
        self.assertEqual(len(private), 5)
        self.assertTrue(all(len(group) == 1 for group in private))
        for profile, group in run.deployments(contract.compile_plans("all")):
            if any(s.command == "autoCompact" for h in group for s in h.steps):
                self.assertEqual(len(group), 2 if profile == "router" else 1)
        reopened = [s for h in contract.compile_plans("maintenance") for s in h.steps
                    if getattr(s, "reopen_before", False)]
        self.assertEqual([s.command for s in reopened], ["find"])

    def test_privilege_matrix_exercises_every_pair(self):
        seen = {}
        for s in m.permissions().steps:
            if "username" in s.request:
                principal = s.request["username"]
            if "client.maint_access" in s.rules:
                expected = s.expect.fields
                seen[principal, s.command] = expected["success"]
                if not expected["success"]:
                    check(expected["reply"], {"ok": 0, "code": 13, "errmsg": "denied"}, {})
                    with self.assertRaises(Violation):
                        check(expected["reply"], {"ok": 0, "code": 2, "errmsg": "invalid"}, {})
        self.assertEqual(len(seen), 12)
        self.assertEqual({pair for pair, allowed in seen.items() if allowed}, {
            ("local", "compact"), ("build", "reIndex"), ("host", "autoCompact")})

    def test_unchanged_active_request_is_a_separate_claim(self):
        start, again, changed, stop, restart, end = [
            s for s in m.unchanged_options().steps if s.command == "autoCompact"]
        self.assertEqual(start.request, again.request)
        self.assertEqual("maint.same", again.review.rule)
        check(again.expect, {"ok": 1}, {})
        check(again.expect, {"ok": 0, "code": 314, "errmsg": "busy"}, {})
        with self.assertRaises(Violation):
            check(again.expect, {"ok": 0, "code": 13, "errmsg": "wrong failure"}, {})
        self.assertFalse(stop.request["autoCompact"])
        self.assertEqual(changed.request, restart.request)
        self.assertFalse(end.request["autoCompact"])
        with self.assertRaises(Violation):
            check(again.review.expect, {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(changed.expect, {"ok": 1}, {})
        check(restart.expect, {"ok": 1}, {})
