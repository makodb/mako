from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import retry_timeouts as wait, replica, voters
from mongo80.terms import Long, Timestamp, Violation, check
import run
import voter_target


class TimeoutTests(unittest.TestCase):
    def test_only_the_reviewed_schedule_has_replication_controls(self):
        plan, = group = run.selected(wait.SUITE, None)
        self.assertEqual(plan, wait.history())
        self.assertTrue(voter_target.timeout_selection(group))
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertRaises(ValueError, voter_target.timeout_selection, [voters.bootstrap(), plan])
        for target in ("memory", "durable"):
            self.assertRaises(ValueError, voter_target.deployment, target, None, None, group)
        i, first = next((i, s) for i, s in enumerate(plan.steps) if getattr(s, "before", None))
        for changed in (replace(first, slot=True), replace(first, before=first.before[:1]),
                        replace(first, before=(replace(first.before[0], via="primary"), *first.before[1:]))):
            forged = replace(plan, steps=(*plan.steps[:i], changed, *plan.steps[i + 1:]))
            self.assertRaises(ValueError, voter_target.timeout_selection, [forged])
            self.assertRaises(ValueError, contract.validate, [forged], contract.rulebook())

    def test_two_connections_reuse_their_prior_writes(self):
        steps = wait.history().steps
        starts = [i for i, s in enumerate(steps) if getattr(s, "before", None) == wait.controls(True)]
        self.assertEqual(len(starts), 8)
        for channel, i in enumerate(starts, 1):
            operations = [steps[i + t] for t in (0, 1, 2, 5, 6)]
            self.assertEqual([run.connection_key(5, op) for op in operations],
                             [5, (5, channel), 5, 5, (5, channel)])
            self.assertTrue(all(s.request == operations[0].request for s in operations))
            self.assertEqual(operations[0].request["writeConcern"], {"w": "majority", "wtimeout": 200})
            self.assertEqual([s.slot for s in steps[i + 3:i + 5]], [0, channel])
            for s in steps[i + 3:i + 5]:
                self.assertNotIn("writeConcern", s.request)
                self.assertEqual(s.request["insert"], "marker")
            self.assertEqual(steps[i + 7].before, wait.controls(False))
            self.assertEqual(steps[i + 7].request["writeConcern"]["w"], 3)
        final, = [s for s in steps if "wait.rows" in s.rules][-1:]
        self.assertEqual(final.expect.fields["cursor"].fields["firstBatch"],
                         [{"_id": 30}, {"_id": 60, "x": 1}, {"_id": 80}, {"_id": 90},
                          {"_id": 140}, {"_id": 150}])

    def test_timeout_is_a_separate_failure_from_the_command(self):
        error = {"code": 64, "codeName": "WriteConcernFailed", "errmsg": "timeout",
                 "errInfo": {"wtimeout": True, "writeConcern": {**wait.ACK, "provenance": "clientSupplied"}}}
        ack = {"ok": 1, "n": 2, "writeConcernError": error}
        first = next(s for s in wait.history().steps if getattr(s, "before", None))
        check(first.expect, ack, {})
        for extra in ({"ok": 0}, {"writeErrors": []}, {"writeConcernError": None},
                      {"writeConcernError": {**error, "errInfo": {"wtimeout": True}}},
                      {"writeConcernError": {**error, "code": 100}}):
            self.assertRaises(Violation, check, first.expect, {**ack, **extra}, {})
        abort = [s for s in wait.history().steps if "wait.finish" in s.rules and s.command == "abortTransaction"]
        self.assertEqual(len(abort), 5)
        check(abort[0].expect, {"ok": 1, "writeConcernError": error}, {})
        repeated = {"ok": 0, "code": 251, "errmsg": "ended", "writeConcernError": error}
        for retry in abort[1:]:
            check(retry.expect, repeated, {})
            self.assertRaises(Violation, check, retry.expect, {"ok": 0, "code": 251, "errmsg": "ended"}, {})

    def test_preparation_time_cannot_move_on_retry(self):
        calls = [s for s in wait.history().steps if s.command == "prepareTransaction"]
        self.assertEqual(len(calls), 7)
        env = {}
        for s in calls[:5]:
            check(s.expect.fields["prepareTimestamp"], Timestamp(200), env)
        self.assertRaises(Violation, check, calls[1].expect.fields["prepareTimestamp"], Timestamp(201), env)

    def test_each_pause_waits_for_a_new_entry_and_is_released_on_exit(self):
        with patch("voter_target.targets.available_port", side_effect=range(22000, 22006)):
            group = voter_target.TimeoutGroup("mongodb", None, None)
        group.roles = {"primary": 2, "left": 0, "right": 1}
        with patch("voter_target.wire.connect") as connect, patch("voter_target.wire.observe") as observe:
            observe.side_effect = [{"ok": 1, "count": Long(4)}, {"ok": 1}, {"ok": 1}]
            group.fixture(wait.controls(True)[0])
            self.assertEqual(group.paused, {"left"})
            group.close()
            self.assertFalse(group.paused)
            self.assertEqual([call.args for call in connect.call_args_list], [(22000,), (22000,)])
            bodies = [call.args[2].request for call in observe.call_args_list]
            self.assertEqual(bodies[1]["timesEntered"], 5)
            self.assertEqual(bodies[2]["mode"], "off")
        for bad in (False, -1, 1.1, 2**31):
            self.assertRaises(ValueError, wait.controls(True)[1].wait_after, bad)
