"""Global fixture hooks must not run concurrently with independent driver deployments."""

from dataclasses import replace
from threading import Barrier, current_thread
import unittest
from unittest.mock import patch

from mongo80 import fail_points, handshake_helpers, oidc_providers, pool_logging, replica
from mongo80 import server_routers, socks_prose, srv_rescans, srv_validators
import run


class ObserverSchedule(unittest.TestCase):
    def test_only_separate_process_clients_are_eligible(self):
        handshake = handshake_helpers.histories()[0]
        self.assertTrue(run.private_observer_group("standalone", [handshake]))
        self.assertFalse(run.private_observer_group("standalone", [handshake, handshake]))
        self.assertFalse(run.private_observer_group(fail_points.PROFILE, [handshake]))
        self.assertFalse(run.private_observer_group("standalone", [replace(handshake, suite="unknown")]))
        self.assertFalse(run.private_observer_group("standalone", []))
        for plan in (*srv_validators.histories(), *pool_logging.histories()):
            self.assertTrue(run.process_wide_observation([plan]))
            self.assertFalse(run.private_observer_group(plan.profile, [plan]))
        for plan in oidc_providers.histories():
            self.assertFalse(run.process_wide_observation([plan]))
            self.assertTrue(run.private_observer_group(plan.profile, [plan]))

    def test_only_the_full_private_router_unit_can_move_to_a_worker(self):
        setup, plan = server_routers.bootstrap(), run.contract.retry_origin.histories()[0]
        self.assertTrue(run.private_observer_group(plan.profile, [setup, plan]))
        self.assertFalse(run.private_observer_group(plan.profile, [plan]))
        self.assertFalse(run.private_observer_group(plan.profile, [replica.bootstrap(), plan]))
        self.assertFalse(run.private_observer_group(plan.profile, [setup, plan, plan]))
        self.assertFalse(run.private_observer_group(plan.profile, [setup, srv_rescans.history("allow")]))

    def test_resolver_finishes_before_private_startup_and_order_is_preserved(self):
        proxy = socks_prose.program(1, "options", False)
        handshake = handshake_helpers.histories()[0]
        polls = (server_routers.PROFILE, [server_routers.bootstrap(), *srv_rescans.histories()])
        initial = (fail_points.PROFILE, srv_validators.histories())
        groups = [("replica", [replica.bootstrap(), proxy]), polls, ("standalone", [handshake]), initial]
        caller = current_thread()
        completed = []
        both = Barrier(2, timeout=5)

        def record(target, binary, profile, group, report, adapter):
            if run.process_wide_observation(group):
                self.assertIs(current_thread(), caller)
                completed.append(group[0].name)
            else:
                self.assertIsNot(current_thread(), caller)
                self.assertEqual(completed, [polls[1][0].name, initial[1][0].name])
                both.wait()
            report["blocked"] = [p.name for p in group]

        with patch.object(run, "mongo_workers", return_value=2), patch.object(run, "run_group", record):
            report = run.evaluate_groups("mongodb", None, groups, None)
        self.assertEqual(report["blocked"], [p.name for _, group in groups for p in group])
        self.assertEqual([t["last"] for t in report["deploymentTimes"]], [g[-1].name for _, g in groups])

    def test_serial_capacity_executes_each_group_in_original_order(self):
        groups = [("standalone", [handshake_helpers.histories()[0]]),
                  (fail_points.PROFILE, srv_validators.histories())]
        seen = []
        def record(target, binary, profile, group, report, adapter):
            seen.append(group)
        with patch.object(run, "mongo_workers", return_value=0), patch.object(run, "run_group", record):
            run.evaluate_groups("mongodb", None, groups, None)
        self.assertEqual(seen, [group for _, group in groups])
