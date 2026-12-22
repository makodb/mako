import unittest
from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace
from unittest.mock import patch

import contract
import driver
import native_links
import obligations
import run
import sources
from mongo80 import server_faults as model
from mongo80.terms import Long, Violation, check


class ServerFaultTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans(model.SUITE)[1:]
        cls.rows = [r for r in sources.rows("unified") if "serverFault" in r]

    def test_all_native_cases_are_opt_in_and_linked(self):
        self.assertEqual(len(self.plans), 112)
        names = {p.name for p in self.plans}
        self.assertTrue(names.isdisjoint(p.name for p in contract.compile_plans("all")))
        self.assertCountEqual(names, [r["serverFault"]["history"] for r in self.rows])
        for plan in self.plans:
            self.assertEqual(plan.profile, model.PROFILE)
            self.assertNotIn("overloadFaults", str(plan.steps))
            self.assertNotIn("overloadApplied", str(plan.steps))
            self.assertNotIn("injected command interruption", str(plan.steps))
            uri = driver.connection_string(27017, plan, None)
            self.assertNotIn("TimeoutMS", uri)
            controls = [s for s in plan.steps if model.CONTROL in s.rules]
            self.assertEqual(len(controls), 2)
            install, disable = controls
            self.assertEqual(disable.request["command"], model.OFF)
            slot = None if plan.suite.startswith("transactions/") else 1
            self.assertEqual([s.request.get("clientSlot") for s in controls], [slot, slot])
            for call in controls:
                self.assertEqual(call.expect.fields["events"], [])
                self.assertEqual(call.request["database"], "admin")
                self.assertTrue(call.request["failPointControl"])

    def test_count_is_a_delta_and_getmore_skips_the_initial_find(self):
        plan = next(p for p in self.plans if p.suite.endswith("getMore-retried") and p.index == 0)
        before, after = [s for s in plan.steps if model.CONTROL in s.rules]
        def observed(n):
            return {"events": [], "success": True, "reply": {"ok": 1.0, "count": n}}

        for start, end in [(234, 236), (Long(234), Long(236)), (2**31 - 1, Long(2**31 + 1))]:
            env = {}
            check(before.expect, observed(start), env)
            check(after.expect, observed(end), env)
        for wrong in (-1, True, 234.0):
            with self.assertRaises(Violation):
                check(before.expect, observed(wrong), {})
        for wrong in (2, 235, 237, Long(235), 236.0, False):
            with self.assertRaises(Violation):
                check(after.expect, observed(wrong), {model.BASE: 234})

    def test_transaction_position_and_client_are_enforced(self):
        plan = next(p for p in self.plans if p.suite.endswith("-writes") and p.index == 0)
        row = next(r for r in self.rows if r["serverFault"]["history"] == plan.name)
        self.assertEqual([s.command for s in plan.steps if s.command],
                         ["create", "insert", "configureFailPoint", "insert", "commitTransaction",
                          "configureFailPoint", "find"])
        with self.assertRaises(ValueError):
            native_links.describe(row, replace(plan, position=1))
        changed = deepcopy(plan)
        install = next(s for s in changed.steps if model.CONTROL in s.rules)
        install.request["clientSlot"] = 1
        with self.assertRaises(ValueError):
            native_links.describe(row, changed)
        with self.assertRaises(ValueError):
            driver.connection_string(27017, changed, None)

    def test_server_installation_and_public_driver_witnesses_are_separate(self):
        row, = [r for r in self.rows if "poolObserver" in r]
        mapped = next(e for e in sources.rows("assertions")
                      if (e["suite"], e["testIndex"]) == (row["suite"], row["testIndex"]))
        obligations.check_case(row, mapped)
        entry = deepcopy(mapped)
        site, = [s for s in entry["sites"] if "serverHistory" in s]
        self.assertEqual(site["basis"], "serverInstallation")
        self.assertEqual(site["path"], row["serverFault"]["path"])
        site["serverHistory"] = row["poolObserver"]["history"]
        with self.assertRaises(ValueError):
            obligations.check_case(row, entry)
        for changed in ({"path": "/tests/0/operations/1"}, {"history": row["history"]}):
            with self.assertRaises(ValueError):
                obligations.check_case({**row, "serverFault": {**row["serverFault"], **changed}}, mapped)
        primary = dict(row)
        del primary["serverFault"]
        self.assertEqual(obligations.disposition(primary, site), ("partial", "faultPlacement"))

    def test_no_relay_and_no_unregistered_controls(self):
        plan = self.plans[0]
        with patch.object(driver, "invoke") as invoke, patch.object(driver.loss, "discard_first") as relay:
            driver.observe("binary", 27017, plan)
            invoke.assert_called_once_with("binary", 27017, plan)
            relay.assert_not_called()
        with self.assertRaises(ValueError):
            driver.connection_string(27017, replace(plan, profile="replica"), None)
        with self.assertRaises(ValueError):
            driver.connection_string(27017, replace(plan, steps=plan.steps[:-1]), None)
        with self.assertRaises(ValueError):
            native_links.validate(self.rows[0], None, {}, set())

    def test_isolated_bootstrap_and_cleanup_failure(self):
        probe, other = self.plans[:2]
        selected = run.selected(model.SUITE, probe.name)
        self.assertEqual(selected, [model.bootstrap(), probe])
        self.assertEqual(list(run.deployments(selected)), [(model.PROFILE, selected)])
        with self.assertRaises(ValueError):
            list(run.deployments([probe]))
        service = SimpleNamespace(profile=model.PROFILE, port=27017)
        for result in ({"side_effect": ValueError("lost connection")},
                       {"return_value": [{"success": False}] * len(probe.steps)}):
            counts = run.empty_counts()
            with patch.object(driver, "observe", **result) as observe, patch("builtins.print"):
                run.execute("memory", [probe, other], service, counts, "binary")
            self.assertEqual(observe.call_count, 1)
            self.assertEqual(counts["blocked"], [other.name])
            self.assertEqual(counts["passedHistories"], 0)
