from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import deployment_scope
import run
import voter_target
from mongo80 import read_isolation, replica, routed_isolation as model, retry_timeouts, voters
from mongo80.terms import Long, Timestamp, Violation, check


class RoutedIsolation(unittest.TestCase):
    def setUp(self):
        self.plan = model.history()
        self.controls = [s for s in self.plan.steps if type(s) is model.Controlled]

    def test_private_router_and_shard_are_one_fixed_schedule(self):
        self.assertEqual(run.selected(model.SUITE, None), [self.plan])
        self.assertEqual(list(run.deployments([self.plan])), [(replica.VOTERS, [self.plan])])
        self.assertTrue(voter_target.routed_lag_selection([self.plan]))
        self.assertTrue(self.plan.steps[0].request["replSetInitiate"]["configsvr"])
        self.assertEqual(self.plan.steps[-1].command, "balancerStart")
        for target in ("memory", "durable"):
            with self.assertRaises(ValueError):
                voter_target.deployment(target, None, None, [self.plan])
        with self.assertRaises(ValueError):
            voter_target.routed_lag_selection([voters.bootstrap(), self.plan])
        for bad in (replace(self.plan, steps=self.plan.steps[:-1]), replace(self.plan, steps=self.plan.steps[1:])):
            with self.assertRaises(ValueError):
                voter_target.routed_lag_selection([bad])

    def test_routing_is_restricted_to_application_commands_and_shard_management(self):
        site = {"history": model.NAME, "profile": replica.VOTERS}
        for step in self.plan.steps:
            self.assertEqual(deployment_scope.targets_router(step, site), step.via == "router")
            if step.command in ("setDefaultRWConcern", "startSession", "endSessions", "enableSharding", "insert"):
                self.assertEqual(step.via, "router")
            if step.command in read_isolation.COMMANDS and "isolation.barrier" not in step.rules:
                self.assertEqual(step.via, "router")
                self.assertIn("isolation.route_read", step.rules)
        counters = [s for s in self.plan.steps if s.command == "serverStatus"]
        self.assertEqual(len(counters), 4)
        self.assertTrue(all(s.via == "primary" and "isolation.shard_counter" in s.rules for s in counters))

    def test_controls_apply_only_to_the_selected_secondaries(self):
        stop, start = self.controls
        self.assertEqual(stop.before, retry_timeouts.controls(True))
        self.assertEqual(start.before, retry_timeouts.controls(False))
        self.assertEqual([s.via for s in stop.before], ["left", "right"])
        for step in self.controls:
            self.assertEqual((step.command, step.via), ("insert", "router"))
        group = voter_target.deployment("mongodb", None, None, [self.plan])
        self.assertTrue(group.config_server)
        group.roles = {"left": 1, "right": 2, "primary": 0}
        group.router = 27033
        with patch.object(group, "fixture") as submit:
            for step in self.controls:
                self.assertEqual(group.select(step, {}), 27033)
            self.assertEqual([c.args[0] for c in submit.call_args_list], [*stop.before, *start.before])
            submit.reset_mock()
            for step in (replace(stop, before=stop.before[:1]), replace(start, via="primary")):
                with self.assertRaises(ValueError):
                    group.select(step, {})
            submit.assert_not_called()
        group.close()

    def test_all_commands_test_inherited_majority_and_explicit_override(self):
        for rule in ("isolation.wait_default", "isolation.wait_majority", "isolation.local", "isolation.released"):
            cases = [s for s in self.plan.steps if rule in s.rules]
            self.assertEqual({s.command for s in cases}, set(read_isolation.COMMANDS))
            for step in cases:
                rc = step.request["readConcern"]
                self.assertEqual(rc["afterClusterTime"], read_isolation.LOCAL)
                if rule == "isolation.wait_default":
                    self.assertEqual(set(rc), {"afterClusterTime"})
                if rule.startswith("isolation.wait"):
                    check(step.expect, {"ok": 0, "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "time"}, {})
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "n": 2}, {})
        for step in self.controls:
            old = {read_isolation.SEED.name: Timestamp(1), read_isolation.LOCAL.name: Timestamp(2)}
            if step == self.controls[0]:
                old.pop(read_isolation.LOCAL.name)
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "n": Long(1), "operationTime": Timestamp(1)}, old)
