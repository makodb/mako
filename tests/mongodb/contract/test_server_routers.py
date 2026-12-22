import unittest
from copy import deepcopy
from dataclasses import replace

import contract
import driver
import native_links
import obligations
import run
import sources
from mongo80 import routed_txn, server_faults, server_routers as model
from mongo80.terms import Long, Violation, check


class RouterFaultTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.setup, *cls.plans = contract.compile_plans(model.SUITE)

    def test_bootstrap_checks_router_local_state_in_both_directions(self):
        self.assertEqual(self.setup, model.bootstrap())
        self.assertEqual(len(self.plans), 62)
        controls = self.setup.steps[-12:]
        for direction in (0, 1):
            group = controls[6 * direction:6 * (direction + 1)]
            self.assertEqual([s.command for s in group],
                             ["configureFailPoint", "ping", "configureFailPoint", "ping", "configureFailPoint", "ping"])
            self.assertEqual([int(isinstance(s, routed_txn.SecondRouter)) ^ direction for s in group],
                             [0, 1, 1, 0, 0, 0])
            check(group[2].expect, {"ok": 1.0, "count": direction}, {})
            with self.assertRaises(Violation):
                check(group[1].expect, {"ok": 0.0, "code": 2}, {})
            with self.assertRaises(Violation):
                check(group[4].expect, {"ok": 1.0, "count": 0}, {})

    def test_control_is_adjacent_to_positive_owner_sample_and_reuses_it_on_cleanup(self):
        for plan in self.plans:
            with self.subTest(plan=plan.name):
                self.assertEqual(plan.profile, model.PROFILE)
                self.assertEqual(plan.owner, "session0")
                self.assertNotIn("private transaction fault", str(plan.steps))
                controls = [i for i, s in enumerate(plan.steps) if model.CONTROL in s.rules]
                start, end = controls
                sample = plan.steps[start - 1]
                self.assertEqual(sample.request["api"], "mongoc_client_session_get_server_id")
                self.assertEqual(sample.expect.fields["value"], routed_txn.SERVER)
                interrupted, = [s for s in plan.steps if model.INTERRUPTION in s.rules]
                self.assertEqual(interrupted, next(s for s in plan.steps[start + 1:end] if s.command))
                self.assertNotIn("routerFault", interrupted.request)
                self.assertNotIn("routerApplied", interrupted.expect.fields)
                self.assertEqual(plan.steps[end + 1].request["api"], "mongoc_client_session_destroy")
                for i in controls:
                    self.assertEqual(plan.steps[i].request["api"], "mongoc_client_command_simple_with_server_id")
                    self.assertEqual(plan.steps[i].expect.fields["server"], routed_txn.SERVER)
                self.assertEqual(plan.steps[end].request["command"], server_faults.OFF)

    def test_cleanup_on_a_reselected_router_does_not_satisfy_the_session_binding(self):
        setup, cleanup = [s for s in self.plans[0].steps if model.CONTROL in s.rules]
        env = {routed_txn.SERVER.name: Long(8)}
        reply = {"events": [], "server": Long(8), "success": True, "reply": {"ok": 1.0, "count": 2}}
        check(setup.expect, reply, env)
        reply["reply"]["count"] = 3
        check(cleanup.expect, reply, env)
        for wrong in (0, 7):
            with self.assertRaises(Violation):
                check(cleanup.expect, {**reply, "server": Long(wrong)}, env)

    def test_source_aliases_and_unsupported_profiles(self):
        links = native_links.routers()
        self.assertEqual(len(links), 64)
        for i in (0, 1):
            self.assertEqual(links[model.RUNNER + ".json", i], links[model.BODY + ".json", i])
        mapped = []
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            if not native_links.targeted(row) or "targetedFault" not in row.get("checked", []):
                continue
            site, = [s for s in entry["sites"] if s.get("serverHistory")]
            self.assertEqual(site["subject"], "targetedFailPoint")
            self.assertEqual(site["path"], f"/tests/{row['testIndex']}/operations/2")
            self.assertEqual(site["status"], "modeled")
            with self.assertRaises(ValueError):
                obligations.check_case({**row, "ordinary": ["replicaset"]}, entry)
            primary = dict(row)
            del primary["serverFault"]
            self.assertEqual(obligations.disposition(primary, site), ("partial", "targetedFault"))
            mapped.append(site["serverHistory"])
        self.assertEqual(len(mapped), 64)
        self.assertEqual(set(mapped), {p.name for p in self.plans})

    def test_private_profile_and_actor_guard(self):
        plan = self.plans[-1]
        selected = run.selected(model.SUITE, plan.name)
        self.assertEqual(list(run.deployments(selected)), [(model.PROFILE, [self.setup, plan])])
        uri = driver.connection_string((27018, 27019), plan, None)
        self.assertIn("directConnection=false", uri)
        self.assertNotIn("TimeoutMS", uri)
        for ports in ((27017, 27017), 27018):
            with self.assertRaises(ValueError):
                driver.connection_string(ports, plan, None)
        changed = deepcopy(plan)
        control = next(s for s in changed.steps if model.CONTROL in s.rules)
        control.request["api"] = "mongoc_client_command_simple"
        for altered in (changed, replace(plan, profile="two-routers")):
            with self.assertRaises(ValueError):
                driver.connection_string((27018, 27019), altered, None)
