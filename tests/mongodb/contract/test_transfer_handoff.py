from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import contract
import driver
import loss
import run
import targets
from mongo80 import owners, replica, routed_txn, routing, shard_transactions as tx, transfer_handoff as model
from mongo80.terms import Long, Timestamp, Unsupported, Violation, check


class TransferHandoff(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans(model.SUITE)

    def test_two_pairs_and_no_extra_seed(self):
        setup, *cases = self.plans
        self.assertEqual(len(cases), 6)
        self.assertEqual(list(run.deployments(self.plans)), [(replica.SHARD_ROUTERS, self.plans)])
        self.assertEqual(setup.steps[:-4], owners.bootstrap().steps)
        self.assertEqual([s.command for s in setup.steps[-4:]], ["hello", "listShards"] * 2)
        self.assertEqual([isinstance(s, routed_txn.SecondRouter) for s in setup.steps[-4:]], [False] * 2 + [True] * 2)
        for step, other in zip(setup.steps[-4:-2], setup.steps[-2:], strict=True):
            self.assertEqual(step.expect, other.expect)
        for plan in cases:
            self.assertEqual(run.selected(model.SUITE, plan.name), [setup, plan])
            uri = driver.connection_string((30001, 30002), plan, None)
            self.assertIn("127.0.0.1:30001,127.0.0.1:30002", uri)
            self.assertIn("directConnection=false", uri)
        deployment = targets.Deployment("durable", None, None, replica.SHARD_ROUTERS)
        deployment.endpoint = targets.Endpoint(Mock(), 30001, router_port=30002, second_router=30003)
        deployment.shard = targets.Endpoint(Mock(), 30004)
        self.assertEqual(deployment.router_ports, (30002, 30003))
        deployment.endpoint.second_router = 30004
        with self.assertRaises(targets.StartupError):
            _ = deployment.router_ports

    def test_snapshot_has_a_causal_dependency_on_both_seeded_balances(self):
        def command(step):
            event, = step.expect.fields["events"]
            return event["command"]

        for plan in self.plans[1:]:
            first, second, debit, credit = [s for s in plan.steps if s.command in ("insert", "update")]
            reads = [s for s in plan.steps if tx.SEED in s.rules and s.command == "find"]
            times = [s for s in plan.steps if tx.TIME in s.rules]
            start, = [s for s in plan.steps if s.request["api"] == "mongoc_client_start_session"]
            self.assertIs(start.request["causalConsistency"], True)
            self.assertEqual([s for s in plan.steps if tx.FLOOR in s.rules], [debit])
            self.assertIn("readConcern", command(credit).absent)
            env = {}
            previous = None
            for i, (seed, read, time) in enumerate(zip((first, second), reads, times, strict=True), 1):
                self.assertEqual(seed.request["opts"]["writeConcern"], {"w": "majority"})
                with self.assertRaises(Violation):
                    check(command(seed).fields["writeConcern"], {"w": 1}, env)
                self.assertEqual(read.request["database"], seed.request["database"])
                self.assertEqual(read.expect.fields["rows"], [{"_id": 1, "balance": 10}])
                self.assertTrue(read.request["useSession"] and read.request["observeTimes"])
                self.assertEqual(command(read).fields["lsid"], command(debit).fields["lsid"])
                expected = {"level": "majority"}
                if previous:
                    expected["afterClusterTime"] = previous
                check(command(read).fields["readConcern"], expected, env)
                stamp = Timestamp(i << 32)
                binding = read.expect.fields["clocks"][0]["operationTime"]
                if previous:
                    with self.assertRaises(Violation):
                        check(binding, Timestamp(previous.value - 1), env.copy())
                check(binding, stamp, env)
                check(time.expect.fields["operationTime"], stamp, env)
                previous = stamp
            rc = command(debit).fields["readConcern"]
            check(rc, {"level": "snapshot", "afterClusterTime": previous}, env)
            for bad in ({}, {"afterClusterTime": Timestamp(1 << 32)}, {"atClusterTime": previous}):
                with self.assertRaises(Violation):
                    check(rc, {"level": "snapshot", **bad}, env)

    def test_both_callback_pairs_and_the_session_handle_follow_the_router(self):
        def event(phase, request, server):
            result = {"commandName": "commitTransaction", "server": Long(server), "phase": phase,
                      "requestId": Long(request)}
            if phase == "failed":
                result.update(streamSocket=True, failure={})
            if phase == "succeeded":
                result["recoveryToken"] = {"generation": request}
            return result
        for plan in self.plans[1:]:
            first, again = [s for s in plan.steps if s.command == "commitTransaction"]
            self.assertTrue(first.request["disableFirstRouter"])
            self.assertEqual(first.request["transferFaults"][0], "lose")
            self.assertEqual(first.expect.fields["commitRoutes"], ["original", "replacement", "replacement"])
            self.assertEqual(model.DECISION in again.rules, first.expect.fields["success"])
            if first.expect.fields["success"]:
                self.assertEqual(again.review.rule, model.REPEAT)
            last = "succeeded" if first.expect.fields["success"] else "failed"
            wanted = first.expect.fields["routerEvents"]
            trace = [event("started", 71, 12), event("failed", 71, 12), event("started", 72, 23), event(last, 72, 23)]
            initial = {routed_txn.SERVER.name: Long(12)}
            for i, other in enumerate((23, 23, 12, 12)):
                wrong = list(trace)
                wrong[i] = {**wrong[i], "server": Long(other)}
                with self.assertRaises(Violation):
                    check(wanted, wrong, initial.copy())
            check(wanted, trace, initial)
            self.assertEqual(initial[model.DESTINATION.name], Long(23))
            initial["transferToken4"] = {"generation": 4}
            token = again.expect.fields["events"][0]["command"].fields["recoveryToken"]
            delivered = first.expect.fields["success"]
            check(token, {"generation": 72 if delivered else 4}, initial)
            with self.assertRaises(Violation):
                check(token, {"generation": 4 if delivered else 72}, initial)
            repeat = again.expect.fields["routerEvents"]
            check(repeat, [event("started", 73, 23), event("succeeded", 73, 23)], initial.copy())
            with self.assertRaises(Violation):
                check(repeat, [event("started", 73, 12), event("succeeded", 73, 12)], initial.copy())
            owner, final = [s for s in plan.steps if model.REPIN in s.rules]
            check(owner.expect.fields["value"], Long(23 if last == "succeeded" else 0), initial)
            check(final.expect.fields["value"], Long(23), initial)

    def test_only_the_latest_delivered_token_selects_the_outcome_and_pin(self):
        plan = self.plans[1]
        _, repeat = [s for s in plan.steps if s.command == "commitTransaction"]
        _, final = [s for s in plan.steps if model.REPIN in s.rules]
        pattern = repeat.expect
        start = {"phase": "started", "commandName": "commitTransaction", "server": Long(23),
                 "requestId": Long(73)}
        error = {"ok": 0, "code": 251, "errmsg": "no recovery shard", "codeName": "NoSuchTransaction",
                 "errorLabels": [model.TRANSIENT]}
        for empty in (True, False):
            token = {} if empty else {"generation": 72}
            env = {pattern.token.name: token, "explicit5": 47, model.DESTINATION.name: Long(23)}
            command = {"commitTransaction": 1, "lsid": {"id": 47}, "txnNumber": Long(1), "autocommit": False,
                       "writeConcern": {"w": "majority", "wtimeout": 10000}, "recoveryToken": token}
            event = {"name": "commitTransaction", "database": "admin", "command": command}
            labels = {model.TRANSIENT: empty, model.UNKNOWN: False}
            terminal = {**start, "phase": "succeeded", "recoveryToken": {"generation": 73}}
            if empty:
                terminal = {**start, "phase": "failed", "failure": error}
            actual = {"success": not empty, "events": [event], "routerEvents": [start, terminal],
                      "commitLabels": labels, "reply": error if empty else {"ok": 1, "recoveryToken": {"generation": 73}}}
            if empty:
                actual["error"] = {"invalidState": False, "server": True, "code": 251, "message": "missing"}
            before = dict(env)
            check(pattern, actual, env)
            self.assertEqual(before, env)
            owner = {"success": True, "events": [], "value": Long(0 if empty else 23)}
            check(final.expect, owner, env)
            with self.assertRaises(Violation):
                check(final.expect, {**owner, "value": Long(23 if empty else 0)}, env)
            for wrong in ({"success": empty}, {"routerEvents": [start, {**terminal, "server": Long(12)}]},
                          {"reply": {**error, "code": 252} if empty else {"ok": 1, "recoveryToken": token}},
                          {"commitLabels": {**labels, model.UNKNOWN: True}},
                          {"events": [{**event, "command": {**command, "recoveryToken": {"generation": 4}}}]}):
                with self.assertRaises(Violation):
                    check(pattern, {**actual, **wrong}, env)
            other = {"generation": 71} if empty else {}
            with self.assertRaises(Violation):
                check(pattern, {**actual, "events": [{**event, "command": {**command, "recoveryToken": other}}]},
                      {**env, pattern.token.name: other})

    def test_only_first_route_disabled_and_only_after_a_complete_response(self):
        for ports in ((31000, 31001), (31001, 31000)):
            first, second = ports
            for script in model.SCRIPTS:
                fault = loss.RouterOutage((31000, 31001), script)
                self.assertIsNone(fault.route(first, "update"))
                self.assertEqual(fault.route(first, "commitTransaction"), "lose")
                self.assertIsNone(fault.route(first, None))
                fault.withhold(first, {"ok": 1})
                for name in (None, "hello", "find", "commitTransaction"):
                    self.assertEqual(fault.route(first, name), "close")
                self.assertIsNone(fault.route(second, "hello"))
                self.assertEqual(fault.route(second, "commitTransaction"), script[1])
                if script[1] == "lose":
                    fault.withhold(second, {"ok": 1})
                self.assertIsNone(fault.route(second, "commitTransaction"))
                self.assertEqual(fault.applied, list(script))
                self.assertEqual(fault.routes, ["original", "replacement", "replacement"])
                with self.assertRaises(Violation):
                    fault.route(second, "commitTransaction")

    def test_reject_unregistered_outages_before_the_first_call(self):
        for ports in (30001, (30001, 30001), (30001, 0), ("host", 30001)):
            with self.assertRaises(ValueError):
                loss.RouterOutage(ports, model.SCRIPTS[0])
        with self.assertRaises(Unsupported):
            model.program(routing.SHARD, ("close", "send"))
        plan = self.plans[1]
        i = next(i for i, s in enumerate(plan.steps) if model.RECOVER in s.rules)
        step = plan.steps[i]
        bad = replace(step, request={**step.request, "disableFirstRouter": False})
        for p in (replace(plan, steps=plan.steps[:i] + (bad,) + plan.steps[i+1:]),
                  replace(plan, profile=replica.SHARDS)):
            with self.assertRaises(ValueError):
                contract.validate([p], contract.rulebook(), "client")
            with patch.object(driver, "invoke") as invoke, self.assertRaises(ValueError):
                driver.observe(None, (30001, 30002), p)
            invoke.assert_not_called()
        outage = loss.RouterOutage((30001, 30002), model.SCRIPTS[0])
        with self.assertRaises(Violation):
            outage.route(30001, "commitTransaction")
        outage.route(30001, "update")
        with self.assertRaises(Violation):
            outage.route(30002, "commitTransaction")
