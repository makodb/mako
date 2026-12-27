"""An installation has to affect this pool and remain isolated from the controller."""

from dataclasses import replace
import unittest
from urllib.parse import parse_qs, urlparse

import contract
import driver
import native_links
import obligations
import run
import sources
from mongo80 import retry_pool
from mongo80 import fail_points, server_discovery as model, server_faults, server_recovery, server_routers
from mongo80.terms import Long, Violation, check


class DiscoveryControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.suite = contract.compile_plans(model.SUITE)
        cls.programs = [p for p in cls.suite if (p.suite, p.index) in model.CASES]

    def test_source_control_and_app_share_the_same_seed_and_distinct_clients(self):
        self.assertEqual(len(self.programs), 7)
        mapped = {(r["suite"], r["testIndex"]): r for r in sources.rows("unified")
                  if native_links.family(r) is model}
        self.assertEqual(set(mapped), native_links.discovery().keys())
        for p in self.suite:
            if retry_pool.selected(p):
                self.assertNotIn((p.suite + ".json", p.index), mapped)
                continue
            row = mapped[p.suite + ".json", p.index]
            self.assertEqual(row["serverFault"]["history"], p.name)
            primary = dict(row)
            del primary["serverFault"]
            source = {"kind": "success", "subject": "failPoint", "path": row["serverFault"]["path"]}
            self.assertEqual(obligations.disposition(primary, source), ("partial", "faultPlacement"))
            self.assertEqual(row["operations"][p.position], "failPoint")
            if (p.suite, p.index) in server_recovery.CASES:
                continue
            self.assertEqual(p.steps[0], replace(server_faults.actor(), rules=p.steps[0].rules))
            install, disable = (s for s in p.steps if model.CONTROL in s.rules)
            self.assertEqual(install, p.steps[5])
            self.assertEqual(disable, p.steps[-1])
            self.assertEqual(install.request["clientSlot"], 1)
            self.assertEqual(disable.request["clientSlot"], 1)
            self.assertEqual(disable.request["command"], server_faults.OFF)
            self.assertEqual(p.steps[6].request["api"], "mongoc_client_pool_pop")
            self.assertEqual(p.steps[-2].request["api"], "mongoc_client_pool_destroy")
            port = (27131, 27132) if p.profile == server_routers.PROFILE else 27131
            uri = urlparse(driver.connection_string(port, p, None))
            self.assertEqual(uri.netloc, "127.0.0.1:27131")
            options = parse_qs(uri.query)
            data = install.request["command"]["data"]
            self.assertEqual(options["appName"], [data["appName"]])
            self.assertTrue(data["closeConnection"])
            heartbeat = model.HEARTBEAT in p.steps[1].rules
            self.assertEqual(data["failCommands"], ["hello", "isMaster" if heartbeat else "ismaster"])
            self.assertEqual("replicaSet" in options, p.profile == server_faults.PROFILE)
            if not heartbeat:
                self.assertEqual(options["serverSelectionTimeoutMS"], ["2000"])
                self.assertEqual(options["heartbeatFrequencyMS"], ["500"])

    def test_exact_profile_and_preflight_required_even_for_one_case(self):
        for p in self.suite:
            expected = {server_faults.PROFILE: [server_faults.bootstrap()],
                        server_routers.PROFILE: [server_routers.bootstrap()], fail_points.PROFILE: []}
            self.assertEqual(run.selected(model.SUITE, p.name), [*expected[p.profile], p])
            with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                driver.connection_string(27131, replace(p, steps=p.steps[:-1]), None)
            with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                driver.connection_string(27131, replace(p, retry_writes=not p.retry_writes), None)
        groups = list(run.deployments(run.selected(model.SUITE, None)))
        self.assertEqual(sum(len(group) for _, group in groups), len(self.suite) + 2)

    def test_recovery_lifetime_preserves_public_observations_without_relay_faults(self):
        cases = server_recovery.CASES
        self.assertEqual(len(cases), 19)
        for p in self.suite:
            if (p.suite, p.index) not in cases:
                continue
            source = cases[p.suite, p.index]
            steps = p.steps
            arm, off = [i for i, s in enumerate(steps) if s.request.get("failPointControl")]
            self.assertEqual((steps[1].command, steps[-1].command), (source.steps[0].command, "find"))
            for i in (1, arm, off, len(steps) - 1):
                self.assertEqual(steps[i].request["clientSlot"], 1)
            self.assertEqual(steps[-1].expect, source.steps[-1].expect)
            self.assertEqual(off, len(steps) - 2)
            self.assertEqual(steps[off - 1].request["api"], "mongoc_client_pool_destroy")
            if source.after_insert:
                self.assertEqual(steps[arm - 1].command, "insert")
            elif source.checkout:
                self.assertEqual(steps[arm - 1].request["api"], "mongoc_client_pool_pop")
                with self.assertRaisesRegex(ValueError, "missing RTT"):
                    driver.invoke(None, 27131, p)
            else:
                self.assertEqual(steps[arm + 1].request["api"], "mongoc_client_pool_new_with_error")
            snapshot, = (s for s in steps if s.request.get("snapshotMonitor"))
            self.assertEqual(snapshot.expect.fields,
                             {k: v for k, v in source.steps[-3].expect.fields.items() if k not in server_recovery.RELAY})
            query = parse_qs(urlparse(driver.connection_string(27131, p, None)).query)
            self.assertEqual(query["retryWrites"], [str(source.retry_writes).lower()])
            self.assertEqual(query["appName"], [source.application])
            self.assertEqual("maxPoolSize" in query, source.queued)
            self.assertEqual("serverMonitoringMode" in query, source.checkout)
            self.assertEqual("socketTimeoutMS" in query, bool(source.socket_ms))
            env = {server_faults.BASE: 2}
            count = steps[off].expect.fields["reply"].fields["count"]
            check(count, 2 + source.times, env)
            for wrong in (2, 3 + source.times):
                with self.assertRaises(Violation):
                    check(count, wrong, env)
            if source.connect_ms == 0:
                self.assertEqual(steps[arm].request["observeIntervalMS"], 750)
                self.assertNotIn("observeIntervalMS", steps[arm - 1].request)
                check(count, 3, env)

    def test_unbounded_monitor_counts_still_require_one_new_entry(self):
        install, disable = (s for s in self.programs[0].steps if model.CONTROL in s.rules)
        env = {}
        initial = {"events": [], "success": True, "reply": {"ok": 1, "count": Long(7)}}
        check(install.expect, initial, env)
        for count in (8, Long(25)):
            check(disable.expect, dict(initial, reply={"ok": 1, "count": count}), env)
        for count in (7, 6, -1, 8.0, True):
            with self.assertRaises(Violation):
                check(disable.expect, dict(initial, reply={"ok": 1, "count": count}), env)
