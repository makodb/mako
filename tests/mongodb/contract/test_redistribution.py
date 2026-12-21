from dataclasses import replace
import unittest
from unittest.mock import MagicMock, Mock, call, patch

import contract
from mongo80 import redistribution as changes, replica
from mongo80.terms import Long, Millis, Violation, check
import run
import wire


class RedistributionTests(unittest.TestCase):
    def test_timed_and_inspected_cases_have_distinct_membership(self):
        plans = run.selected("redistribution", None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), len(plans) - 1)
        for profile, (first, case) in groups:
            self.assertEqual(profile, replica.ROUTER)
            self.assertEqual(first.name, replica.ROUTER_INIT)
            self.assertTrue(any(s.command in ("unshardCollection", "reshardCollection") for s in case.steps))
        timed, = contract.compile_plans("reshard-clock")
        rest = contract.compile_plans("reshard-control")
        self.assertCountEqual([h.name for h in [timed, *rest]], [h.name for h in plans[1:]])
        self.assertNotIn(timed, contract.compile_plans("fast"))

    def test_only_automatic_completion_has_a_five_minute_floor(self):
        a, b = (s for s in changes.automatic().steps if s.command == "hello")
        env = {}
        reply = {"ok": 1, "msg": "isdbgrid"}
        check(a.expect, {**reply, "localTime": Millis(25)}, env)
        for value in (Millis(300024), Millis(0), 300025):
            with self.assertRaises(Violation):
                check(b.expect, {**reply, "localTime": value}, env)
        check(b.expect, {**reply, "localTime": Millis(300025)}, env)
        for h in changes.schedules():
            self.assertFalse(any(s.command == "hello" for s in h.steps))

    def test_wait_only_for_an_empty_result_on_the_private_namespace(self):
        ns = "db.local"
        observe = changes.observe(ns, changes.NEW)
        row = {"type": "op", "op": "command", "shard": "config", "desc": "service", "ns": ns,
               "originatingCommand": {"reshardCollection": ns, "key": changes.NEW},
               "totalOperationTimeElapsedSecs": Long(0)}

        def reply(rows):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate", "firstBatch": rows}}

        with patch.object(wire, "observe", side_effect=[reply([]), reply([row, row])]), \
                patch.object(wire.time, "sleep"):
            wire.exchange(None, 1, observe, {})
        for change in ({"ns": "other.db"}, {"totalOperationTimeElapsedSecs": -1}, {"shard": "absent"},
                       {"originatingCommand": {"reshardCollection": ns, "key": changes.RANGE}}):
            with patch.object(wire, "observe", return_value=reply([row, {**row, **change}])) as poll:
                with self.assertRaises(Violation):
                    wire.exchange(None, 1, observe, {})
                poll.assert_called_once()
        with patch.object(wire, "observe", return_value=reply([])), \
                patch.object(wire.time, "monotonic", side_effect=[0, 31]):
            with self.assertRaisesRegex(TimeoutError, "resharding"):
                wire.exchange(None, 1, observe, {})

    def test_disallow_retargeting_or_rescheduling_private_decisions(self):
        for h in changes.schedules():
            change, = (s for s in h.steps if s.start_before)
            decision = h.steps[h.steps.index(change) - 1]
            self.assertEqual(decision.request[decision.command], change.request["reshardCollection"])
            for old, new in ((change, replace(change, start_before=1)),
                             (decision, replace(decision, request={decision.command: "other.c", "$db": "admin"}))):
                altered = replace(h, steps=tuple(new if s is old else s for s in h.steps))
                with self.assertRaisesRegex(ValueError, "private resharding"):
                    contract.validate([altered], contract.rulebook())

    def test_commit_publishes_new_support_abort_protects_original(self):
        for h in changes.schedules():
            response, = (s for s in h.steps if s.command == "reshardCollection")
            drop, = (s for s in h.steps if s.command == "dropIndexes")
            committed = "reshape.replace" in response.rules
            self.assertIn("refine.drop" if committed else "refine.last", drop.rules)
            check(response.expect, {"ok": int(committed)}, {})
            with self.assertRaises(Violation):
                check(response.expect, {"ok": int(not committed)}, {})
            data = h.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([d["_id"] for d in data], [1, 2, 3, 4, 5])
            self.assertEqual(data[3]["code"], 15)

    def test_long_receive_restores_transport_budget_even_on_error(self):
        step = next(s for s in changes.automatic().steps if s.command == "reshardCollection")
        conn = Mock()
        conn.gettimeout.return_value = 10
        with patch.object(wire, "receive", side_effect=TimeoutError):
            with self.assertRaises(TimeoutError):
                wire.completion(conn, 3, step)
        self.assertEqual(conn.settimeout.call_args_list, [call(600), call(10)])

    def test_monitor_write_and_decision_precede_initiator_reply(self):
        plan = changes.overlap("commit")
        normal, peer = MagicMock(), MagicMock()
        sent = []

        def regular(conn, number, step, env):
            self.assertIs(conn, normal.__enter__.return_value)
            sent.append(step.command)

        def dispatch(conn, number, step, env):
            self.assertIs(conn, peer.__enter__.return_value)
            sent.append(step.command)

        def receive(conn, number):
            self.assertIs(conn, peer.__enter__.return_value)
            sent.append("complete")
            return {"ok": 1}

        profile = Mock(profile=replica.ROUTER, router_port=24001, port=24000)
        report = {"failures": [], "passedHistories": 0, "passedSteps": 0}
        with patch.object(wire, "connect", side_effect=[normal, peer]) as connect, \
                patch.object(wire, "exchange", side_effect=regular), \
                patch.object(wire, "dispatch", side_effect=dispatch), patch.object(wire, "receive", side_effect=receive):
            run.execute("memory", [plan], profile, report, None)
        self.assertEqual(connect.call_args_list, [call(profile.router_port), call(profile.router_port)])
        start = sent.index("reshardCollection")
        self.assertEqual(sent[start:start + 5],
                         ["reshardCollection", "aggregate", "insert", "commitReshardCollection", "complete"])
        self.assertEqual(report["passedSteps"], len(plan.steps))
        self.assertEqual(report["passedHistories"], 1)

    def test_removal_permits_an_independent_unique_key(self):
        h = changes.unshard("test", True)
        duplicate = h.steps[-3].expect.fields["writeErrors"][0]
        self.assertEqual(duplicate.fields["code"].value, 11000)
        self.assertEqual(h.steps[-2].expect.fields["cursor"].fields["firstBatch"], [])
        data = h.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(len(data), 4)
