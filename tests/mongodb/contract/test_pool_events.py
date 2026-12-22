from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace
import unittest

import contract
import pool_relay
import pool_target
import run
import sources
from mongo80 import pool_events as model
from mongo80.terms import Unsupported, Violation, check
import wire


class PoolObserverTests(unittest.TestCase):
    def test_ready_once_and_clearing_a_paused_pool_does_not_publish_twice(self):
        pool = model.Pool()
        with self.assertRaises(Unsupported):
            pool.take("blocked")
        pool.ready()
        pool.ready()
        pool.take("one")
        pool.clear(True)
        pool.clear(True)
        pool.release()
        self.assertFalse(pool.available)
        self.assertEqual([next(iter(e)) for e in pool.events],
                         ["poolReadyEvent", "connectionCheckedOutEvent", "poolClearedEvent",
                          "connectionCheckedInEvent", "connectionClosedEvent"])
        with self.assertRaises(Unsupported):
            pool.release()

    def test_timeout_interruption_has_precise_borrower_identity_and_order(self):
        expected = model.interrupted(1).steps[0].expect["cmap"]
        log = pool_target.Recording()
        for callback, ident in (("CheckedOut", 1), ("CheckedIn", 1), ("CheckedOut", 2),
                                ("clear", 0), ("CheckedIn", 2), ("Closed", 2),
                                ("CheckedOut", 3), ("CheckedIn", 3)):
            if callback == "clear":
                log.connection("poolClearedEvent", SimpleNamespace(interrupt_connections=True))
            else:
                log.connection("connection" + callback + "Event", SimpleNamespace(connection_id=ident))
        check(expected, log.cmap, {})
        self.assertFalse(log.during)
        for i, key, bad in [(3, "interruptInUseConnections", False), (4, "id", 1), (5, "id", 1), (6, "id", 2)]:
            wrong = deepcopy(log.cmap)
            next(iter(wrong[i].values()))[key] = bad
            if i == 6:
                wrong[-1]["connectionCheckedInEvent"]["id"] = bad
            with self.assertRaises(Violation):
                check(expected, wrong, {})
        with self.assertRaises(Violation):
            check(expected, log.cmap[:5] + log.cmap[6:], {})

    def test_population_cases_require_distinct_evidence(self):
        error, retain, stable = model.histories()[:3]
        row = {"skipped": 1, "closed": 1, "faults": 1, "state": [{"poolReadyEvent": {}}],
               "changes": ["Standalone"]}
        for plan in retain, stable:
            check(plan.steps[0].expect, row, {})
        row["state"].append({"poolClearedEvent": {"interruptInUseConnections": False}})
        row["changes"].append("Unknown")
        for plan in retain, stable:
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, row, {})
        row.update(skipped=3, pings=[False, True], unknown=True)
        with self.assertRaises(Violation):
            check(error.steps[0].expect, row, {})
        row["state"].append({"poolReadyEvent": {}})
        check(error.steps[0].expect, row, {})
        for change in ({"unknown": False}, {"faults": 0}, {"pings": [True, True]}):
            with self.assertRaises(Violation):
                check(error.steps[0].expect, {**row, **change}, {})

    def test_relay_enforces_scope_and_finite_schedule(self):
        plan = model.interrupted(0)
        schedule = pool_relay.Schedule(plan)
        self.assertIsNone(schedule.next_fault())
        schedule.application("insert")
        self.assertFalse(schedule.started.is_set())
        schedule.application("find")
        self.assertTrue(schedule.started.is_set())
        schedule.enable(True)
        self.assertTrue(all(schedule.next_fault()["blockTimeMS"] == 1500 for _ in range(4)))
        self.assertIsNone(schedule.next_fault())
        greeting = wire.frame(7, {"hello": 1, "client": {"application": {"name": schedule.app}}, "$db": "admin"})
        pool_relay.greeting(greeting, schedule.app)
        with self.assertRaises(Violation):
            pool_relay.greeting(greeting, "another")
        with self.assertRaises(ValueError):
            pool_target.observe(1, replace(plan, profile="standalone"))

    def test_cmapped_programs_have_a_private_replica_and_no_libmongoc_credit(self):
        plans = contract.compile_plans("pool-events")
        names = {p.name for p in plans}
        self.assertEqual(len(names), 6)
        self.assertFalse(names.intersection(p.name for p in contract.compile_plans("all")))
        groups = list(run.deployments(run.selected("pool-events", None)))
        self.assertEqual([len(g) for profile, g in groups if profile == "replica"], [2, 2, 2])
        rows = [row for row in sources.rows("unified") if row.get("history") in names]
        self.assertEqual({r["history"] for r in rows}, names)
        self.assertTrue(all("runnerSkipLine" in row for row in rows))
        registry = contract.rulebook()
        for plan in plans:
            self.assertTrue(all(registry[k]["witness"] == "pool-events" for k in plan.steps[0].rules))
