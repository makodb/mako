from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import obligations
import published_pool_events
import pool_relay
import pool_target
import run
import sources
from mongo80 import pool_events as model, pool_faults, pool_logs, pool_prose, pool_recovery, server_faults, server_routers
from mongo80.terms import Long, Unsupported, Violation, check
import wire


class PoolObserverTests(unittest.TestCase):
    def test_setup_counter_preserves_driver_bson_width_and_cleanup_order(self):
        class Int64(int):
            pass

        plan = pool_faults.histories()[0]
        request = plan.steps[0].request
        commands = []

        def command(doc):
            commands.append(doc)
            return {"ok": 1, "count": 4 if len(commands) == 1 else Int64(5)}

        setup = SimpleNamespace(admin=SimpleNamespace(command=command))
        control = pool_target.Control(setup, request, pool_target.Recording())
        with patch.dict("sys.modules", {"bson.int64": SimpleNamespace(Int64=Int64)}):
            with self.assertRaises(Violation):
                control.enable(False)
            control.enable(True)
            with self.assertRaises(Violation):
                control.enable(True)
            control.enable(False)
        self.assertEqual(commands, [request["install"], request["off"]])
        self.assertIs(type(control.results["install"]["count"]), int)
        self.assertIs(type(control.results["off"]["count"]), Long)
        self.assertEqual(control.results["off"]["count"], 5)

    def test_installed_controls_use_a_private_process_for_each_published_case(self):
        plans = contract.compile_plans(pool_faults.SUITE)
        self.assertEqual(len(plans), 18)
        greetings = [*pool_recovery.installed(), pool_recovery.integration_timeout()]
        groups = list(run.deployments(run.selected(pool_faults.SUITE, None)))
        self.assertEqual(len(groups), len(plans))
        self.assertCountEqual([g[-1].name for _, g in groups], [p.name for p in plans])
        for profile, group in groups:
            plan = group[-1]
            bootstrap = {server_faults.PROFILE: server_faults.bootstrap, server_routers.PROFILE: server_routers.bootstrap}
            self.assertEqual(group[:-1], [bootstrap[profile]()] if profile in bootstrap else [])
            req = plan.steps[0].request
            self.assertNotIn("fault", req)
            if "appName" in req["install"]["data"]:
                self.assertEqual(req["install"]["data"]["appName"], req["options"]["appname"])
            else:
                self.assertTrue(plan.suite.endswith("/cancel-server-check"))
            self.assertEqual(req["off"], server_faults.OFF)
            with self.assertRaises(ValueError):
                pool_target.observe(1, replace(plan, name="unpublished"))
            expected = plan.steps[0].expect
            env = {}
            check(expected["install"], {"ok": 1, "count": 7}, env)
            increment = req["install"]["mode"].get("times", 1) if plan in greetings else 1
            check(expected["off"], {"ok": 1, "count": 7 + increment}, env)
            for bad in (7, 6, 8.0):
                with self.assertRaises(Violation):
                    check(expected["off"], {"ok": 1, "count": bad}, env)
            if plan.suite == model.INTERRUPT:
                with self.assertRaises(Violation):
                    check(expected["off"], {"ok": 1, "count": 12}, env)

    def test_public_clear_counts_cannot_be_replaced_by_socket_identity_or_server_entries(self):
        plans = {p.name: p for p in [pool_recovery.streaming(), *pool_recovery.installed()]}
        self.assertEqual(len(plans), 9)
        total = 0
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            name = row.get("poolObserver", {}).get("history")
            if name not in plans:
                continue
            step, = plans.pop(name).steps
            self.assertEqual("install" in step.request, "serverFault" in row)
            sites = [s for s in entry["sites"] if s.get("observerHistory") == name]
            self.assertEqual([s["subject"] for s in sites],
                             (["waitForEvent"] if "waitCount" in step.expect else []) +
                             (["assertEventCount"] if step.request["finalSnapshot"] else []))
            primary = {k: v for k, v in row.items() if k != "poolObserver"}
            for site in sites:
                total += 1
                self.assertEqual((site["status"], site["basis"]), ("modeled", "poolEvents"))
                self.assertEqual(obligations.disposition(primary, site), ("partial", "socketIdentity"))
            if "waitCount" in step.expect:
                check(step.expect["waitCount"], 2, {})
                with self.assertRaises(Violation):
                    check(step.expect["waitCount"], 0, {})
            if "finalCount" in step.expect:
                with self.assertRaises(Violation):
                    check(step.expect["finalCount"], 2, {})
                check(step.expect["finalCount"], int("intervalMS" not in step.request), {})
        self.assertFalse(plans)
        self.assertEqual(total, 14)

    def test_pool_installation_must_cover_the_exact_on_and_off_paths(self):
        mapping = published_pool_events.installed()
        entries = [(r, a) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                   if "poolFault" in r]
        self.assertEqual(len(entries), 6)
        for row, assertions in entries:
            plan = mapping[row["suite"], row["testIndex"]]
            controls = [s for s in assertions["sites"] if s["subject"] == "failPoint"]
            self.assertEqual([s["path"] for s in controls], row["poolFault"]["paths"])
            self.assertEqual(len(controls), 2 if plan.suite == model.ERROR else 1)
            for site in controls:
                self.assertEqual(site["serverHistory"], plan.name)
                self.assertEqual(site["basis"], "serverInstallation")
                primary = dict(row)
                del primary["poolFault"]
                self.assertEqual(obligations.disposition(primary, site), ("partial", "faultPlacement"))
            other = deepcopy(row)
            other["poolFault"]["paths"].pop()
            with self.assertRaises(ValueError):
                obligations.check_case(other, assertions)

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

    def test_pool_programs_have_private_deployments_and_no_libmongoc_credit(self):
        plans = contract.compile_plans("pool-events")
        names = {p.name for p in plans}
        self.assertEqual(len(names), len(plans))
        self.assertFalse(names.intersection(p.name for p in contract.compile_plans("all")))
        groups = list(run.deployments(run.selected("pool-events", None)))
        self.assertTrue(all(len(g) == 1 for profile, g in groups if profile == "standalone"))
        replicas = [len(g) for profile, g in groups if profile == "replica"]
        self.assertEqual(replicas, [2 for p in plans if p.profile == "replica"])
        rows = [row for row in sources.rows("unified") if row.get("history") in names]
        self.assertEqual({r["history"] for r in rows}, {p.name for p in model.histories()})
        extras = {row["poolObserver"]["history"] for row in sources.rows("unified") if "poolObserver" in row}
        installed = pool_recovery.installed() + pool_logs.installed()
        prose = {p.name for p in pool_prose.histories()}
        self.assertTrue(prose.isdisjoint(extras))
        self.assertEqual({r["history"] for r in rows} | extras | prose, names | {p.name for p in installed})
        self.assertTrue(all("runnerSkipLine" in row for row in rows))
        registry = contract.rulebook()
        for plan in plans:
            self.assertTrue(all(registry[k]["witness"] == "pool-events" for k in plan.steps[0].rules))

    def test_idle_counter_needs_a_live_listener_and_an_initial_snapshot(self):
        from mongo80 import pool_supplement as extra, runner_cases
        step, = extra.runner(runner_cases.IDLE, 0).steps
        log = pool_target.Recording()
        initial = log.borrowed
        log.connection(extra.TAKE, SimpleNamespace(connection_id=8))
        self.assertEqual(log.borrowed, 1)
        log.connection(extra.GIVE, SimpleNamespace(connection_id=8))
        observed = {"before": initial, "control": True, "activity": log.cmap, "after": log.borrowed}
        check(step.expect, observed, {})
        for bad in ({"activity": []}, {"before": 1}, {"after": 1}, {"control": False}):
            with self.assertRaises(Violation):
                check(step.expect, {**observed, **bad}, {})

    def test_plain_subscriptions_never_need_a_fault_schedule(self):
        from unittest.mock import patch
        from mongo80 import pool_supplement
        import sys
        driver = {"pymongo": SimpleNamespace(MongoClient=object),
                  "pymongo.errors": SimpleNamespace(PyMongoError=RuntimeError)}
        for plan in pool_supplement.histories():
            if plan.suite.startswith("unified/"):
                with patch.dict(sys.modules, driver), patch.object(pool_target, "runner") as observe:
                    pool_target.observe(1234, plan)
                    observe.assert_called_once_with(1234, plan.steps[0].request)

    def test_appending_metadata_cannot_recycle_the_original_connection(self):
        from mongo80 import pool_supplement as extra
        for append in (False, True):
            step, = extra.ping(append).steps
            self.assertEqual("append" in step.request, append)
            uses = 2 if append else 1
            sequence = [extra.CREATED, extra.READY] + [extra.TAKE, extra.GIVE] * uses
            events = [{name: {"id": 8}} for name in sequence]
            check(step.expect, {"commands": model.pair("ping", True) * uses, "cmap": events}, {})
            changed = events[:-2] + [{extra.TAKE: {"id": 9}}, {extra.GIVE: {"id": 9}}]
            for malformed in (events[1:], events[1::-1] + events[2:], changed,
                              events + [{"connectionClosedEvent": {"id": 8}}]):
                with self.assertRaises(Violation):
                    check(step.expect["cmap"], malformed, {})

    def test_runner_readiness_is_bound_to_the_borrowed_connection(self):
        from mongo80 import pool_supplement as extra, runner_cases
        step, = extra.runner(runner_cases.CMAP, 0).steps
        events = [{name: {"id": 8}} for name in (extra.READY, extra.TAKE, extra.GIVE)]
        check(step.expect, {"acknowledged": True, "cmap": events}, {})
        for malformed in (events[:-1], events[::-1], events + events,
                          [events[0], {extra.TAKE: {"id": 9}}, events[2]]):
            with self.assertRaises(Violation):
                check(step.expect, {"acknowledged": True, "cmap": malformed}, {})

    def test_observer_bindings_require_a_unique_history_profile_path_and_shape(self):
        import obligations
        import unified
        rows = zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
        row, entry = next((r, e) for r, e in rows if r["suite"] == "unified/entity-client-cmap-events.json")
        name = row["poolObserver"]["history"]
        deployed = {row["history"]: "standalone", name: "standalone"}
        unified.validate_links([row], deployed, set())
        for programs, peers in [({row["history"]: "standalone"}, set()), (deployed, {name}),
                                ({**deployed, name: "replica"}, set())]:
            with self.assertRaises(ValueError):
                unified.validate_links([row], programs, peers)
        for edit in ({"history": row["history"]}, {"paths": []}, {"paths": ["/tests/0/operations/0"]}):
            bad = {**row, "poolObserver": {**row["poolObserver"], **edit}}
            with self.assertRaises(ValueError):
                unified.validate_links([bad], deployed, set())
            with self.assertRaises(ValueError):
                obligations.check_case(bad, entry)
        for i, edit in [(0, {"observerHistory": name}), (1, {"observerHistory": row["history"]}),
                        (2, {"subject": "connectionClosedEvent"}), (3, {"basis": "commandEvents"})]:
            wrong = deepcopy(entry)
            wrong["sites"][i].update(edit)
            with self.assertRaises(ValueError):
                obligations.check_case(row, wrong)

    def test_application_faults_ignore_hellos_and_count_only_the_first_request(self):
        from mongo80 import monitor_recovery, pool_supplement
        for suite, (_, command, timeout) in monitor_recovery.APPLICATION.items():
            plan = pool_supplement.network(suite)
            schedule = pool_relay.Schedule(plan)
            schedule.enable(True)
            self.assertIsNone(schedule.next_fault("hello"))
            self.assertIsNone(schedule.next_fault("insert" if command == "find" else "find"))
            self.assertIsNotNone(schedule.next_fault(command))
            self.assertIsNone(schedule.next_fault(command))
            expected = plan.steps[0].expect["cmap"]
            bad = [pool_supplement.CLEAR] if timeout else []
            with self.assertRaises(Violation):
                check(expected, bad, {})
            if suite == monitor_recovery.POOL:
                with self.assertRaises(Violation):
                    check(expected, expected[::-1], {})

    def test_empty_clear_group_does_not_pass_when_the_insert_escapes_the_handshake(self):
        from mongo80 import monitor_recovery, pool_supplement
        for suite in monitor_recovery.CHECKOUT:
            plan = pool_supplement.network(suite)
            schedule = pool_relay.Schedule(plan)
            self.assertIsNone(schedule.next_fault())
            schedule.enable(True)
            self.assertIsNone(schedule.next_fault("insert"))
            self.assertIsNotNone(schedule.next_fault())
            expected = plan.steps[0].expect
            observed = {"failed": True, "outcome": [{"_id": 1}, {"_id": 2}], "ready": True, "faults": 1,
                        "commands": [], "labels": list(pool_supplement.LABELS), "cmap": []}
            check(expected, observed, {})
            for bad in ({"faults": 0}, {"ready": False}, {"commands": model.pair("insert", False)},
                        {"labels": ["RetryableError"]}, {"cmap": ["poolClearedEvent"]}):
                with self.assertRaises(Violation):
                    check(expected, {**observed, **bad}, {})

    def test_three_retry_checkins_allow_reuse_but_no_leaked_borrower(self):
        from mongo80 import pool_supplement as extra
        step, = extra.retries().steps
        pairs = [{label: {"id": key}} for key in [1, 2, 2] for label in [extra.TAKE, extra.GIVE]]
        check(step.expect["cmap"], pairs, {})
        wrong = deepcopy(pairs)
        wrong[1][extra.GIVE]["id"] = 2
        for bad in (wrong, pairs[:-1], pairs[:2] + pairs, pairs[::-1]):
            with self.assertRaises(Violation):
                check(step.expect["cmap"], bad, {})
        req = step.request
        document = {"find": req["collection"], "filter": {}, "$db": req["database"]}
        message = pool_relay.overloaded(wire.frame(71, document), req, 3)
        reply = wire.reply(message, 71)
        self.assertEqual(reply["code"], 2)
        check(step.expect["labels"], reply["errorLabels"], {})
        for change in ({"filter": {"x": 1}}, {"$db": "other"}, {"find": "wrong"}):
            with self.assertRaises(Violation):
                pool_relay.overloaded(wire.frame(71, {**document, **change}), req, 3)

    def test_election_needs_a_new_primary_and_no_pool_clear_on_the_application_client(self):
        from mongo80 import pool_supplement as extra
        plan = extra.election()
        step, = plan.steps
        self.assertIn(extra.ELECTION, step.rules)
        self.assertFalse(contract.mandatory_reviews([plan], contract.rulebook()))
        for ports in (1, (1, 2), (1, 1, 2), (1, 2, 0), ("localhost", 2, 3)):
            with self.assertRaises(ValueError):
                pool_target.observe(ports, plan)
        observed = {"before": 1, "after": 2, "servers": [1, 2], "commands": model.pair("insert", True) * 2,
                    "cmap": [], "outcome": [{"_id": i} for i in range(1, 7)]}
        check(step.expect, observed, {})
        for bad in ({"after": 1, "servers": [1, 1]}, {"servers": [1, 3]}, {"cmap": [{extra.CLEAR: {}}]}):
            with self.assertRaises(Violation):
                check(step.expect, {**observed, **bad}, {})
