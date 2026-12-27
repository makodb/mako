import unittest
from unittest.mock import patch

import contract
from mongo80 import configured, dedicated_auto, owners, partition_cleanup, partition_drain, replica
from mongo80 import analysis_workload, result_cases, routing, sample_markers
from mongo80.fields import values
from mongo80.settings import Settings
from mongo80.terms import Violation, check
import run
import targets


class SettingsTests(unittest.TestCase):
    def test_startup_failure_preserves_finished_histories_and_does_not_save_logs(self):
        report = {"passedHistories": 7, "failures": [], "blocked": ["earlier"]}
        plans = [configured.startup(False), configured.startup(True)]
        with patch.object(targets, "server", return_value=unittest.mock.MagicMock()) as mock_server, \
                patch("builtins.print"), patch.object(run, "execute") as execute:
            mock_server.return_value.__enter__.side_effect = RuntimeError("test marker")
            run.run_group("memory", None, "configured", plans, report, None)
            execute.assert_not_called()
        self.assertEqual(report["passedHistories"], 7)
        self.assertEqual(report["blocked"], ["earlier", *(p.name for p in plans)])
        self.assertEqual(report["failures"][0]["type"], "startup")
        self.assertNotIn("test marker", str(report))

    def test_mutations_are_isolated_from_all_other_histories(self):
        plans = contract.compile_plans("all")
        groups = list(run.deployments(plans))
        self.assertEqual(set(p.name for p in plans), {p.name for _, group in groups for p in group})
        private = {p.name: p for p in (*partition_cleanup.timed(), dedicated_auto.program("cleanup"),
                                      dedicated_auto.program("watched"),
                                      result_cases.occupied(),
                                      partition_drain.program("left", indexed=True, cleanup=True))}
        samples = {p.name: p for p in (*sample_markers.cases(), analysis_workload.measured())}
        observed = {k: p for k, p in contract.applied_cases().items()
                    if any(s.command == "setParameter" for s in p.steps)}
        self.assertEqual(len(observed), 42)
        for profile, group in groups:
            if any(step.command == "setParameter" for h in group for step in h.steps):
                if group[-1].name in observed:
                    setup = routing.bootstrap() if profile == replica.ROUTER else replica.bootstrap()
                    self.assertEqual(group, [setup, observed.pop(group[-1].name)])
                    continue
                if profile == replica.ROUTER:
                    self.assertEqual(group, [routing.bootstrap(), samples.pop(group[-1].name)])
                    continue
                if profile == replica.SHARDS:
                    self.assertEqual(group, [owners.bootstrap(), private.pop(group[-1].name)])
                    continue
                if profile == contract.query_telemetry.PROFILE:
                    from mongo80 import query_logs
                    self.assertIn(group[-1], query_logs.histories())
                else:
                    self.assertIn(profile, ("standalone", "configured"))
                self.assertEqual(len(group), 1)
        self.assertFalse(private)
        self.assertFalse(samples)
        self.assertFalse(observed)
        restart = next(h for h in plans if h.name == "settings_restart")
        self.assertTrue(restart.steps[-1].reopen_before)
        self.assertIn(restart, contract.compile_plans("storage"))
        with self.assertRaises(Violation):
            check(restart.steps[-1].expect, {"ok": 1, "allowDiskUseByDefault": False}, {})

    def test_rejection_does_not_modify_the_parameter(self):
        m = Settings("invalid")
        key = "transactionLifetimeLimitSeconds"
        for value, strict, expected in ((30, True, 60), (30, False, 30), (0, False, 30)):
            m.set(key, value, strict=strict)
            m.get(key, details=True, marker=0, comment="check marker")
            step = m.m.steps[-1]
            self.assertEqual(values(step.request, "<parameter>"), [key])
            detail = {"value": expected, "settableAtRuntime": True, "settableAtStartup": True}
            check(step.expect, {"ok": 1, key: detail}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, key: {**detail, "settableAtRuntime": False}}, {})

    def test_scan_guard_is_selective(self):
        plan = run.selected("settings", "settings_scan")[0]
        queries = [s for s in plan.steps if s.command == "find"]
        self.assertEqual(["settings.no_scan" in s.rules for s in queries],
                         [True, False, False, False, True, False])
        with self.assertRaises(Violation):
            check(queries[0].expect, {"ok": 1, "cursor": {"firstBatch": []}}, {})

    def test_configured_restart_restores_startup_values_and_nested_defaults(self):
        self.assertEqual(configured.arguments(), (
            "--setParameter", "allowDiskUseByDefault=false", "--setParameter", "notablescan=true",
            "--setParameter", "logComponentVerbosity={command: 3, storage: {journal: 1}}"))
        plan = configured.startup(True)
        self.assertEqual(plan.profile, "configured")
        self.assertIn(plan, contract.compile_plans("storage"))
        self.assertEqual([s.reopen_before for s in plan.steps[-4:]], [True, False, False, False])
        settings = {"verbosity": 0, "query": {"verbosity": -1}, "command": {"verbosity": 3},
                    "storage": {"verbosity": -1, "journal": {"verbosity": 1}}}
        detail = {"value": settings, "settableAtRuntime": True, "settableAtStartup": True}
        for step in (plan.steps[0], plan.steps[-4]):
            check(step.expect, {"ok": 1, "logComponentVerbosity": detail}, {})
            for stale in ({"verbosity": 1}, {"command": {"verbosity": -1}}, {"query": {"verbosity": 2}}):
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1, "logComponentVerbosity": {
                        **detail, "value": {**settings, **stale}}}, {})

    def test_runtime_parameter_filter_excludes_startup_only_timeout(self):
        wildcard, all_values, details, startup, runtime = configured.selections().steps
        both = {"ok": 1, "logLevel": 0, "transactionLifetimeLimitSeconds": 60,
                "allowDiskUseByDefault": True}
        full = {**both, "localLogicalSessionTimeoutMinutes": 30}
        for step in (wildcard, all_values, startup):
            check(step.expect, full, {})
            with self.assertRaises(Violation):
                check(step.expect, both, {})
        check(runtime.expect, both, {})
        with self.assertRaises(Violation):
            check(runtime.expect, full, {})
        with self.assertRaises(Violation):
            check(details.expect, full, {})
