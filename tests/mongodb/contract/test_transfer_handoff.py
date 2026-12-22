from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import contract
import driver
import loss
import run
import targets
from mongo80 import owners, replica, routed_txn, routing, transfer_handoff as model
from mongo80.terms import Long, Unsupported, Violation, check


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
            self.assertEqual(model.REPEAT in again.rules, first.expect.fields["success"])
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
