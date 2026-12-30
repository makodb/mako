from dataclasses import replace
import errno
from threading import Barrier
import unittest
from unittest.mock import MagicMock, Mock, call, patch

import contract
from mongo80 import redistribution as changes, replica
from mongo80.terms import Long, Millis, Violation, check
import run
import targets
import mako_test_ports
import wire


class RedistributionTests(unittest.TestCase):
    def test_reshard_default_collation_has_two_complete_catalog_transitions(self):
        plan = changes.collation()
        lookups = [s for s in plan.steps if s.command == "listCollections"]
        self.assertEqual(len(lookups), 2)
        self.assertEqual(*lookups)
        request, listing = [s for s in plan.steps if "reshape.catalog" in s.rules]
        self.assertNotIn("collation", request.request)
        self.assertEqual(request.review.rule, "reshape.collation")
        original = [{"key": {"_id": 1}, "name": "_id_"}, {"key": {"code": 1}, "name": "code_1"}]
        replacement = [{"key": {"v": 1}, "name": "v_1"}]
        def catalog(rows):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": request.request["reshardCollection"],
                                         "firstBatch": rows}}
        for additions in ([], replacement):
            env = {}
            check(request.expect, {"ok": int(bool(additions))}, env)
            check(listing.expect, catalog(original + additions), env)
            with self.assertRaises(Violation):
                check(listing.expect, catalog(original + ([] if additions else replacement)), env)
            with self.assertRaises(Violation):
                check(listing.expect, catalog(original[:1] + additions), env)
        with self.assertRaises(Violation):
            check(request.review.expect, {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(listing.review.expect, catalog(original + replacement), {})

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
        removals = contract.compile_plans("unsharding")
        self.assertEqual(len(removals), 2)
        self.assertCountEqual([h.name for h in [timed, *rest, *removals]], [h.name for h in plans[1:]])
        fast = contract.compile_plans("fast")
        for h in [timed, *removals]:
            self.assertNotIn(h, fast)
        for h in rest:
            self.assertIn(h, fast)

    def test_long_private_runs_overlap_without_sharing_verdict_state(self):
        groups = list(run.deployments(run.selected("redistribution", None)))
        scheduled = [g[1] for _, g in groups if run.private_replacement(g[1])]
        self.assertEqual(len(scheduled), 5)
        controls = [h for h in scheduled if not contract.long_replacement(h)]
        self.assertEqual(len(controls), 2)
        self.assertEqual({rule for h in controls for s in h.steps for rule in s.rules
                          if rule in ("reshape.zone", "reshape.catalog")},
                         {"reshape.zone", "reshape.catalog"})
        for h in controls:
            self.assertIn(h, contract.compile_plans("fast"))
        foreground = next(g[1] for _, g in groups if g[1] not in scheduled)
        rendezvous = Barrier(len(scheduled) + 1, timeout=10)
        seen = []

        def evaluate(target, binary, profile, group, report, adapter):
            first, case = group
            self.assertEqual(first.name, replica.ROUTER_INIT)
            self.assertEqual(report, run.empty_counts())
            seen.append(report)
            if case is foreground or run.private_replacement(case):
                rendezvous.wait()
            report["passedSteps"] = len(first.steps)
            report["passedHistories"] = 1
            report["passingWitnesses"] = {"setup": 1, case.name: 2}
            report["blocked"].append(case.name)
            report["failures"].append({"history": case.name})
            report["sourceReviews"].append({"history": case.name})

        with patch.object(run, "run_group", evaluate):
            result = run.evaluate_groups("memory", None, groups, None)
        names = [group[1].name for _, group in groups]
        self.assertEqual(len({id(report) for report in seen}), len(groups))
        self.assertEqual(result["blocked"], names)
        for field in ("failures", "sourceReviews"):
            self.assertEqual([f["history"] for f in result[field]], names)
        self.assertEqual(result["passingWitnesses"], {"setup": len(groups), **dict.fromkeys(names, 2)})
        self.assertEqual(result["passedSteps"], sum(len(g[0].steps) for _, g in groups))
        self.assertEqual(result["passedHistories"], len(groups))
        self.assertEqual([time["last"] for time in result["deploymentTimes"]], names)
        for item in result["deploymentTimes"]:
            self.assertEqual(set(item), {"profile", "first", "last", "histories", "seconds"})
            self.assertEqual((item["profile"], item["first"], item["histories"]),
                             (replica.ROUTER, replica.ROUTER_INIT, 2))
            self.assertGreaterEqual(item["seconds"], 0)

    def test_eight_private_clocks_and_two_expirations_can_overlap_on_mako(self):
        timed, = contract.compile_plans("reshard-clock")
        setup = next(run.deployments(run.selected("redistribution", None)))[1][0]
        groups = [(replica.ROUTER, [setup, replace(timed, name=f"move{i}")]) for i in range(8)]
        for i, rule in enumerate(("expiry.await", "sampler.purge", "count.value")):
            probe = replace(timed, name=f"probe{i}", profile="standalone",
                            steps=(replace(timed.steps[0], rules=(rule,)),))
            groups.append(("standalone", [probe]))
        rendezvous = Barrier(len(groups), timeout=10)

        def evaluate(target, binary, profile, group, report, adapter):
            rendezvous.wait()
            report["passedHistories"] = len(group)

        with patch.object(run, "run_group", evaluate):
            report = run.evaluate_groups("durable", None, groups, None)
        self.assertEqual(report["passedHistories"], 19)
        self.assertEqual([item["last"] for item in report["deploymentTimes"]],
                         [g[-1].name for _, g in groups])

    def test_isolated_routers_leave_the_foreground_free(self):
        groups = list(run.deployments(run.selected("redistribution", None)))
        short = next((profile, group) for profile, group in groups if not run.private_replacement(group[-1]))
        other = next(run.deployments(run.selected("graph", None)))
        sync = Barrier(2, timeout=10)
        with patch.object(run, "run_group", side_effect=lambda *args: sync.wait()):
            report = run.evaluate_groups("memory", None, [short, other], None)
        self.assertEqual([d["profile"] for d in report["deploymentTimes"]], [replica.ROUTER, other[0]])

    def test_independent_batches_can_overlap_without_splitting_a_deployment(self):
        selected = run.selected("fast", None)
        groups = [(p, group) for p, group in run.deployments(selected)
                  if p in ("standalone", "replica") and len(group) >= 20]
        groups = [next(g for g in groups if g[0] == profile) for profile in ("standalone", "replica")]
        original = [[h.name for h in group] for _, group in groups]
        sync = Barrier(2, timeout=10)

        def evaluate(target, binary, profile, group, report, adapter):
            sync.wait()
            index = int(profile == "replica")
            self.assertEqual([p.name for p in group], original[index])
            report["passedHistories"] = len(group)
            report["blocked"].append(group[0].name)
            report["historyTimes"].append({"history": group[0].name, "profile": profile, "seconds": index + 1})

        with patch.object(run, "run_group", evaluate):
            report = run.evaluate_groups("memory", None, groups, None)
        self.assertEqual(report["passedHistories"], sum(len(group) for _, group in groups))
        self.assertEqual(report["blocked"], [group[0] for group in original])
        self.assertEqual([e["history"] for e in report["slowestHistories"]], [g[0] for g in reversed(original)])
        self.assertNotIn("historyTimes", report)

    def test_unbound_ephemeral_ports_cannot_be_allocated_twice(self):
        # Both calls try 25001 first. Only the UDP claim remains by the
        # second call, so it must skip that candidate and try 25002.
        busy = Mock()
        busy.bind.side_effect = OSError(errno.EADDRINUSE, "already claimed")
        first, second = MagicMock(), MagicMock()
        for sock in (first, second):
            sock.__enter__.return_value = sock
            sock.getsockname.side_effect = lambda s=sock: s.bind.call_args.args[0]
        with patch.object(mako_test_ports, "_start", return_value=25001 - mako_test_ports._FIRST), \
                patch.object(mako_test_ports, "_claims", []), \
                patch.object(mako_test_ports.socket, "socket", side_effect=[
                    Mock(), first, busy, Mock(), Mock(), second]):
            self.assertEqual([targets.available_port(), targets.available_port()], [25001, 25002])
            busy.bind.assert_called_once_with(("127.0.0.1", 25001))

    def test_offline_server_keeps_its_port(self):
        first = targets.available_port()
        # Force the first candidate again after its TCP reservation closes.
        with patch.object(mako_test_ports, "_start", return_value=first - mako_test_ports._FIRST):
            second = targets.available_port()
        self.assertNotEqual(first, second)
        for port in (first, second):
            self.assertIn(port, range(1024, 32768))

    def test_shared_deployments_are_ineligible_for_long_jobs(self):
        groups = list(run.deployments(run.selected("reshard-clock", None)))
        profile, group = groups[0]
        with patch.object(run, "run_group") as evaluate:
            with self.assertRaisesRegex(ValueError, "private"):
                run.evaluate_groups("memory", None, [(profile, [*group, group[-1]])], None)
            evaluate.assert_not_called()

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

    def test_completed_key_removal_has_an_independent_minimum(self):
        a, b = (s for s in changes.unshard("explicit", True).steps if s.command == "hello")
        env = {}
        check(a.expect, {"ok": 1, "msg": "isdbgrid", "localTime": Millis(90)}, env)
        for elapsed in (0, 299999):
            with self.assertRaises(Violation):
                check(b.expect, {"ok": 1, "msg": "isdbgrid", "localTime": Millis(90 + elapsed)}, env)
        check(b.expect, {"ok": 1, "msg": "isdbgrid", "localTime": Millis(300090)}, env)
        self.assertFalse(any(s.command == "hello" for s in changes.stop_unshard().steps))

    def test_cancel_requires_an_active_local_unshard_request(self):
        ns = "private.items"
        local = changes.local_request(ns)
        value = {"type": "op", "op": "command", "active": True, "secs_running": Long(1),
                 "command": {"unshardCollection": ns, "$db": "admin"}}

        def check_rows(rows):
            check(local.expect, {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate",
                                                    "firstBatch": rows}}, {})

        check_rows([value])
        for rows in ([], [value, value], [{**value, "active": False}], [{**value, "secs_running": 0}],
                     [{**value, "command": {"unshardCollection": "other.items", "$db": "admin"}}]):
            with self.assertRaises(Violation):
                check_rows(rows)

    def test_stop_unshard_only_targets_the_owned_namespace_with_the_key_intact(self):
        h = changes.stop_unshard()
        original, = (s for s in h.steps if s.start_before)
        ns = original.request["unshardCollection"]
        start = h.steps.index(original) - original.start_before
        self.assertEqual(h.steps[start], changes.local_request(ns))
        decision = h.steps[h.steps.index(original) - 1]
        self.assertEqual(decision.request, {"abortUnshardCollection": ns, "$db": "admin"})
        with self.assertRaises(Violation):
            check(original.expect, {"ok": 1}, {})
        self.assertIn("refine.last", next(s for s in h.steps if s.command == "dropIndexes").rules)
        self.assertEqual([d["_id"] for d in h.steps[-1].expect.fields["cursor"].fields["firstBatch"]],
                         [1, 2, 3, 4, 5])
        forged = replace(decision, request={"abortUnshardCollection": "elsewhere.c", "$db": "admin"})
        with self.assertRaisesRegex(ValueError, "private resharding"):
            contract.validate([replace(h, steps=tuple(forged if s is decision else s for s in h.steps))],
                              contract.rulebook())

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

        def observe(conn, number, step, env):
            regular(conn, number, step, env)
            return {"ok": 1}

        profile = Mock(profile=replica.ROUTER, router_port=24001, port=24000)
        report = {"failures": [], "passedHistories": 0, "passedSteps": 0}
        with patch.object(wire, "connect", side_effect=[normal, peer]) as connect, \
                patch.object(wire, "exchange", side_effect=regular), patch.object(wire, "observe", side_effect=observe), \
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
