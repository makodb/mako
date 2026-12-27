import unittest
from dataclasses import replace

import contract
import driver_model
import run
import sources
from mongo80 import estimated, replica, session_store
from mongo80.terms import Long, Violation, check


class PublishedReadTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name: p for p in contract.compile_plans("published-reads")}

    def test_source_links_include_both_peers_and_eight_live_cases(self):
        mapped = [r for r in sources.rows("unified") if r.get("history", "").startswith(
            ("driver-estimate_", "driver-local_source_", "count_"))]
        self.assertEqual({r["history"] for r in mapped},
                         (set(self.plans) - {"driver-explicit_estimate"}) | {c.name for c in estimated.CASES})
        self.assertTrue(all("expectResult" not in vector and "outcome" not in vector
                            for vector in sources.rows("published_reads")))

    def test_ordinary_missing_view_and_comment(self):
        for suffix, count in (("0", 3), ("1", 3), ("2", 0), ("5", 2), ("-comment_0", 3), ("-comment_1", 3)):
            name = "driver-estimate_estimatedDocumentCount" + ("" if suffix.startswith("-") else "_") + suffix
            step = self.plans[name].steps[-1]
            self.assertEqual(step.expect.fields["count"], Long(count))
            self.assertIs(type(step.expect.fields["count"]), Long)
            [evt] = step.expect.fields["events"]
            cmd = evt["command"]
            self.assertEqual(evt["name"], "count")
            self.assertTrue(set(cmd.absent).issuperset({"query", "skip", "limit"}))
            self.assertEqual("comment" in cmd.fields, "-comment" in suffix)
            self.assertEqual(cmd.fields.get("maxTimeMS"), 6000 if suffix == "1" else None)
            with self.assertRaises(Violation):
                check(cmd, {**cmd.fields, "query": {}}, {})

    def test_view_setup_observes_drop_and_admits_only_namespace_absence(self):
        p = self.plans["driver-estimate_estimatedDocumentCount_5"]
        seed, drop, create, count = p.steps
        self.assertEqual([s.command for s in p.steps], ["insert", "drop", "create", "count"])
        target = count.request["collection"]
        self.assertEqual(drop.request["collection"], target)
        self.assertEqual(drop.expect.fields["events"][0]["command"].fields["drop"], target)
        native = drop.expect.fields["native"]
        issue = {"code": 26, "domain": "server", "message": "missing"}
        check(native, {"success": True}, {})
        check(native, {"success": False, "error": issue}, {})
        for wrong in (dict(issue, code=13), dict(issue, domain="client")):
            with self.assertRaises(Violation):
                check(native, {"success": False, "error": wrong}, {})
        for steps in ((seed, create, count), (seed, create, drop, count)):
            with self.assertRaisesRegex(ValueError, "count view setup"):
                contract.validate([replace(p, steps=steps)], contract.rulebook(), "client")

    def test_explicit_session_prevents_dispatch(self):
        p = self.plans["driver-explicit_estimate"]
        step, = [s for s in p.steps if s.request["api"] == estimated.API]
        self.assertTrue(step.request["useSession"])
        self.assertEqual(step.expect.fields["events"], [])
        self.assertEqual(step.expect.fields["count"], -1)
        with self.assertRaises(Violation):
            check(step.expect, {"events": [], "success": True, "count": Long(0)}, {})

    def test_session_aggregation_uses_the_admin_database(self):
        for i in range(2):
            plan = self.plans[f"driver-local_source_{i}"]
            self.assertTrue(any(s.command == "insert" for s in plan.steps))
            last = plan.steps[-1]
            [evt] = last.expect.fields["events"]
            self.assertEqual(evt["database"], "admin")
            self.assertEqual(evt["command"].fields["aggregate"], 1)
            self.assertEqual(last.expect.fields["rows"], [{"dummy": "dummy field"}])
            with self.assertRaises(Violation):
                check(evt["command"], {**evt["command"].fields, "allowDiskUse": False}, {})

    def test_session_cache_is_synchronized_before_each_local_measurement(self):
        local = [self.plans[f"driver-local_source_{i}"] for i in range(2)]
        setup = session_store.bootstrap()
        self.assertEqual([s.command for s in setup.steps[-4:]],
                         ["startSession", "refreshSessions", "aggregate", "endSessions"])
        self.assertEqual(setup.steps[-2].pending, session_store.batch([]))
        self.assertEqual(list(run.deployments([setup, *local])),
                         [(replica.STORE, [setup, p]) for p in local])
        for p in local:
            self.assertEqual(run.selected("published-reads", p.name), [setup, p])
            with self.assertRaisesRegex(ValueError, "session store schedule"):
                contract.validate([replace(p, profile="replica")], contract.rulebook(), "client")
            with self.assertRaises(Violation):
                check(p.steps[-1].expect.fields["rows"], [], {})

    def test_no_retry_for_count_error_or_close(self):
        for peer in estimated.CASES:
            plan, (response,) = peer.compile()
            self.assertFalse(plan.retry_reads)
            self.assertEqual(response is None, peer.close)
            self.assertNotIn(plan, driver_model.local_plans())
            [step] = plan.steps
            [event] = step.expect.fields["events"]
            with self.assertRaises(Violation):
                check(step.expect.fields["events"], [event, event], {})
            with self.assertRaises(Violation):
                check(step.expect.fields["count"], Long(0), {})
