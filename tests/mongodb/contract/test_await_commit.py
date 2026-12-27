from dataclasses import replace
from unittest.mock import patch
import unittest

import contract
from mongo80 import await_commit as wait, replica, voters
from mongo80.terms import Long, Timestamp, Unsupported, Violation, check, resolve
import reference_report
import run
import voter_target


class AwaitCommitTests(unittest.TestCase):
    def test_one_exact_private_five_member_schedule(self):
        plan, = group = run.selected(wait.SUITE, None)
        self.assertEqual(plan, wait.history())
        self.assertTrue(voter_target.await_selection(group))
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertRaises(ValueError, voter_target.await_selection, [voters.bootstrap(), plan])
        for target in ("memory", "durable"):
            self.assertRaises(ValueError, voter_target.deployment, target, None, None, group)
        i, early = next((i, s) for i, s in enumerate(plan.steps) if s.start_before)
        self.assertEqual(early.via, plan.steps[i - early.start_before].via)
        self.assertEqual(early.via, "reader")
        for modified in (replace(early, before=()), replace(early, start_before=2), replace(early, via="primary")):
            altered = replace(plan, steps=(*plan.steps[:i], modified, *plan.steps[i + 1:]))
            self.assertRaises(ValueError, voter_target.await_selection, [altered])
            self.assertRaises(ValueError, contract.validate, [altered], contract.rulebook())

    def test_pause_barriers_and_isolation(self):
        controls = [gate for step in wait.history().steps for gate in step.before]
        for via in wait.ROLES[1:]:
            enabled, parked, disabled = [gate for gate in controls if gate.via == via]
            self.assertEqual(enabled.command().request["mode"], "alwaysOn")
            self.assertEqual(parked.command(Long(7)).request["timesEntered"], 8)
            self.assertEqual(disabled.command().request["mode"], "off")
            if via == "reader":
                self.assertEqual(enabled.command().request["data"], {"namespace": wait.NS})
            for bad in (True, None, -1, 2**31 - 1):
                self.assertRaises(Unsupported, parked.command, bad)
            for bad in (replace(enabled, via="primary"), replace(enabled, point="failCommand")):
                self.assertRaises(Unsupported, bad.command)

    def test_cleanup_when_an_observation_fails(self):
        with patch("targets.available_port", side_effect=range(10000, 10010)):
            group = voter_target.AwaitGroup("mongodb", None, None)
        group.roles = {k: i for i, k in enumerate(wait.ROLES)}
        gate = wait.Gate("reader", wait.PARK, "enable")
        with patch("wire.connect"), patch("wire.observe", side_effect=[{"ok": 0}, {"ok": 1}]) as observe:
            self.assertRaises(Violation, group.control, gate)
            group.close()
        self.assertEqual(observe.call_args.args[2].request, replace(gate, action="disable").command().request)
        self.assertFalse(group.enabled)

    def test_position_moves_strictly_past_the_bound_applied_time(self):
        def status(committed, applied, term=2):
            def stamp(n):
                return {"ts": Timestamp(n), "t": Long(term)}
            return {"ok": 1, "term": Long(term), "myState": 2,
                    "optimes": {"lastCommittedOpTime": stamp(committed), "appliedOpTime": stamp(applied)}}

        env = {wait.SEED.name: Timestamp(20)}
        saved = wait.position(saved=True)
        for bad in (status(20, 21), status(19, 19), status(0, 21)):
            with self.assertRaises(Violation):
                check(saved.expect, bad, env)
            self.assertEqual(set(env), {wait.SEED.name})
        check(saved.expect, status(19, 22), env)
        self.assertEqual(env[wait.KNOWN.name], Timestamp(22))
        held = next(s for s in wait.history().steps if s.start_before)
        env[wait.LIVE.name] = Long(99)
        self.assertEqual(resolve(held.request, env)["lastKnownCommittedOpTime"], {"ts": Timestamp(22), "t": Long(2)})
        insert = next(s for s in wait.history().steps if "await.insert" in s.rules)
        def write(stamp):
            return {"ok": 1, "n": 1, "operationTime": Timestamp(stamp)}
        self.assertRaises(Violation, check, insert.expect, write(22), env)
        check(insert.expect, write(23), env)
        after = wait.position(after=True)
        check(after.pending, status(22, 23), env)
        self.assertRaises(Violation, check, after.expect, status(22, 23), env)
        check(after.expect, status(23, 25), env)
        for bad in (status(23, 22), status(23, 25, term=3)):
            self.assertRaises(Violation, check, after.expect, bad, env)

    def test_empty_then_new_then_empty(self):
        held, row, last = [s for s in wait.history().steps if s.command == "getMore"][:3]
        env = {wait.LIVE.name: Long(77)}
        def response(batch, ident=77):
            return {"ok": 1, "cursor": {"id": Long(ident), "ns": wait.NS, "nextBatch": batch}}
        check(held.expect, response([]), env)
        check(row.expect, response(wait.ROWS[2:]), env)
        check(last.expect, response([]), env)
        for reply in (response([], 0), response(wait.ROWS[2:]), response(wait.ROWS[:1])):
            self.assertRaises(Violation, check, held.expect, reply, env)
        self.assertRaises(Violation, check, row.expect, response([]), env)
        self.assertRaises(Violation, check, last.expect, response(wait.ROWS[2:]), env)

    def test_no_deadline_credit_for_elapsed_or_unmeasured_response(self):
        n, step = next((i, s) for i, s in enumerate(wait.history().steps, 1) if s.start_before)
        seen = [(wait.NAME, n, step)]
        report = wait.observation(30, 32, 37)
        limit = wait.MAX_MS * 1_000_000
        self.assertEqual(reference_report.await_window([report], seen),
                         [{"history": wait.NAME, "beforeReleaseNS": 2, "elapsedNS": 7, "maxTimeMS": wait.MAX_MS}])
        for invalid in ((1, 5, 4), (1, 0, 4), (0, 1, limit), (0, True, 2), (None, None, 0)):
            self.assertRaises(Violation, wait.observation, *invalid)
        for bad in ([], [report, report], [{**report, "history": "wrong"}], [{**report, "elapsedNS": limit}],
                    [{**report, "elapsedNS": True}], [{**report, "beforeReleaseNS": 8}]):
            self.assertRaises(ValueError, reference_report.await_window, bad, seen)
        self.assertRaises(ValueError, reference_report.await_window, [report], [])
        with patch("voter_target.select.select", return_value=([1], [], [])):
            self.assertRaisesRegex(Violation, "getMore", voter_target.require_pending, {n: 1}, awaiting=True)
