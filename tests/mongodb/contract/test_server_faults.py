import unittest
from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace
from unittest.mock import patch

import contract
import driver
import failpoint_target
import native_links
import obligations
import run
import sources
from mongo80 import concern_errors, fail_points, server_commit, server_crud, server_faults as model, server_writes
from mongo80 import bulk_faults, insert_details, maintenance, server_log_controls, stream_recovery
from mongo80.terms import Long, Violation, check


class ServerFaultTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        all_plans = contract.compile_plans(model.SUITE)[1:]
        # Only published programs are in the unified assertion denominator.
        # test_suites separately reconciles all independent control histories.
        published = {p.name: p for p in native_links.registered().values()}
        cls.plans = [p for p in all_plans if p.name in published]
        cls.published = published
        cls.watch = [p for p in all_plans if p.suite == stream_recovery.SUITE]
        cls.prose = [p for p in all_plans if p.suite == bulk_faults.SUITE]
        cls.compaction = [p for p in all_plans if p.suite == maintenance.CONTROL_SUITE]
        cls.rows = [r for r in sources.rows("unified") if "serverFault" in r and native_links.family(r) is model]

    def test_all_native_cases_are_opt_in_and_linked(self):
        self.assertEqual(self.compaction, list(maintenance.controlled()))
        self.assertEqual(self.prose, list(bulk_faults.histories()))
        self.assertEqual(self.prose, contract.compile_plans("bulk-faults"))
        self.assertEqual([insert_details.native()], contract.compile_plans("insert-faults"))
        self.assertEqual(self.watch, list(stream_recovery.histories()))
        self.assertEqual(self.watch, contract.compile_plans("stream-recovery"))
        self.assertTrue({p.name for p in self.watch}.isdisjoint(p.name for p in contract.compile_plans("all")))
        self.assertTrue({p.name for p in self.prose}.isdisjoint(p.name for p in contract.compile_plans("all")))
        self.assertTrue({p.name for p in self.compaction}.isdisjoint(p.name for p in contract.compile_plans("all")))
        self.assertEqual(len(self.plans), 272)
        self.assertEqual({p.name: p for p in self.plans}, self.published)
        names = {p.name for p in self.plans}
        self.assertTrue(names.isdisjoint(p.name for p in contract.compile_plans("all")))
        self.assertEqual(len(self.rows), 276)
        self.assertEqual(names, {r["serverFault"]["history"] for r in self.rows})
        for plan in self.plans:
            standalone = plan.suite.startswith((concern_errors.PREFIX, server_crud.PREFIX, server_log_controls.SUITE))
            expected = fail_points.PROFILE if standalone else model.PROFILE
            self.assertEqual(plan.profile, expected)
            self.assertNotIn("overloadFaults", str(plan.steps))
            self.assertNotIn("overloadApplied", str(plan.steps))
            self.assertNotIn("injected command interruption", str(plan.steps))
            uri = driver.connection_string(27017, plan, None)
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))
            self.assertNotIn("TimeoutMS", uri)
            controls = [s for s in plan.steps if model.CONTROL in s.rules]
            self.assertEqual(len(controls), 2)
            install, disable = controls
            self.assertEqual(disable.request["command"], model.disable(install.request["command"]))
            separate = plan.suite.startswith(("backpressure/", "change_streams/", server_log_controls.SUITE)) or (
                plan.suite == "unified/poc-retryable-reads" and not plan.retry_reads)
            slot = 1 if separate else None
            self.assertEqual([s.request.get("clientSlot") for s in controls], [slot, slot])
            for call in controls:
                self.assertEqual(call.expect.fields["events"], [])
                self.assertEqual(call.request["database"], "admin")
                self.assertTrue(call.request["failPointControl"])

    def test_commit_probe_reads_before_retrying_the_identical_request(self):
        steps = server_commit.preflight()
        lost = [i for i, s in enumerate(steps) if s.dropped]
        self.assertEqual(len(lost), 2)
        for i, expected in zip(lost, (0, 2)):
            loss, off, read, retry, verify = steps[i:i + 5]
            self.assertEqual(off.request["mode"], "off")
            self.assertNotEqual(read.lane, loss.lane)
            self.assertEqual(retry.request, loss.request)
            self.assertEqual(verify.request, read.request)
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "n": expected}])
            self.assertFalse(retry.dropped)
        self.assertEqual(steps[-4].request["data"], {"closeConnection": False})

    def test_only_previous_singleton_can_precede_commit_visibility(self):
        steps = server_commit.preflight()
        (index, wait), = [(i, s) for i, s in enumerate(steps) if s.pending]
        self.assertEqual(steps[index + 1].request, steps[index - 2].request)
        self.assertTrue(steps[index - 2].dropped)
        sockets = failpoint_target.Connections(None, 1234, model.bootstrap())
        sockets.connections[wait.lane] = object()

        def observed(*values):
            return {"ok": 1.0, "cursor": {"id": Long(0), "firstBatch": [{"_id": 1, "n": n} for n in values]}}

        with patch("wire.observe", side_effect=[observed(1), observed(2)]) as observe, patch("wire.time.sleep"):
            sockets.check(index, wait)
            self.assertEqual(observe.call_count, 2)
            self.assertEqual(observe.call_args_list[0], observe.call_args_list[1])
        for invalid in (observed(), observed(0), observed(3), observed(1, 2), observed("1"), {"ok": 0}):
            with patch("wire.observe", side_effect=[invalid]) as observe, self.assertRaises(Violation):
                sockets.check(index, wait)
            self.assertEqual(observe.call_count, 1)
        with (patch("wire.observe", return_value=observed(1)), patch("wire.time.monotonic", side_effect=[0, 30]),
              self.assertRaisesRegex(TimeoutError, "committed write")):
            sockets.check(index, wait)
        with self.assertRaises(ValueError):
            sockets.check(index, replace(wait, lane=fail_points.WORKER))

    def test_member_write_attempts_and_commit_counts(self):
        programs = [p for p in self.plans if any(server_commit.RULE in s.rules for s in p.steps)]
        self.assertEqual(len(programs), 37)
        for plan in programs:
            install, disable = [s for s in plan.steps if model.CONTROL in s.rules]
            self.assertEqual(install.request["command"]["configureFailPoint"], model.PRIMARY)
            self.assertEqual(disable.request["command"], {"configureFailPoint": model.PRIMARY, "mode": "off"})
            call, = [s for s in plan.steps if server_commit.RULE in s.rules]
            self.assertNotIn("writeFaults", call.request)
            self.assertNotIn("lostWriteReplies", call.expect.fields)
            self.assertTrue(call.request["observeAttemptErrors"])
            self.assertIs(plan.steps[-1], disable)
            self.assertEqual(plan.steps[-2].command, "find")
            self.assertEqual(server_commit.INSERT_COUNT in disable.rules,
                             plan.suite.endswith("/insertMany") and plan.index == 2)
            events = call.expect.fields["attemptEvents"]
            self.assertEqual(len(events), 2 * len(call.expect.fields["events"]))
            for start, end in zip(events[::2], events[1::2]):
                self.assertEqual(start["requestId"].name, end["requestId"].name)
                self.assertEqual(start["commandName"], end["commandName"])
            losses = sum(e["phase"] == "failed" for e in events)
            self.assertEqual(losses, sum(e.get("streamSocket", False) for e in events))
            self.assertGreater(losses, 0)
            observed = {"events": [], "success": True, "reply": {"ok": 1.0, "count": 50 + losses}}
            check(disable.expect, observed, {model.BASE: 50})
            with self.assertRaises(Violation):
                check(disable.expect, observed, {model.BASE: 51})
            if server_commit.INSERT_COUNT in disable.rules:
                self.assertEqual(losses, 2)
                check(disable.expect, observed, {model.BASE: 49})
                for bad in (True, "52", 52.0):
                    with self.assertRaises(Violation):
                        check(disable.expect, {**observed, "reply": {"ok": 1, "count": bad}}, {model.BASE: 50})
            else:
                with self.assertRaises(Violation):
                    check(disable.expect, observed, {model.BASE: 49})
            if "data" not in install.request["command"]:
                for i, e in enumerate(events):
                    if e["phase"] == "failed":
                        self.assertNotIn("reply", e)
                        self.assertEqual(events[i + 2]["phase"], "succeeded")
                        self.assertTrue({"value", "n"}.intersection(events[i + 2]["reply"].fields))

    def test_cleanup_cannot_switch_the_point_or_leave_it_armed(self):
        plan = next(p for p in self.plans if any(server_commit.RULE in s.rules for s in p.steps))
        row = next(r for r in self.rows if r["serverFault"]["history"] == plan.name)
        steps = list(deepcopy(plan.steps))
        arm, off = [s for s in steps if model.CONTROL in s.rules]
        off.request["command"] = model.OFF
        with self.assertRaises(ValueError):
            native_links.describe(row, replace(plan, steps=tuple(steps)))
        with self.assertRaises(ValueError):
            driver.connection_string(27017, replace(plan, steps=tuple(steps)), None)
        self.assertEqual(model.disable(arm.request["command"])["configureFailPoint"], model.PRIMARY)

    def test_retry_clients_and_lookup_limits(self):
        programs = list(native_links.retry_programs().values())
        self.assertEqual(len(programs), 40)
        for p in programs:
            for s in p.steps:
                self.assertFalse({"readFaults", "findFaults", "interruptSession", "closeRequest"} & s.request.keys())
                self.assertFalse({"readFaultsApplied", "findFaultsApplied", "interruptedCommand", "closedRequest"}
                                 & s.expect.fields.keys())
        grids = [p for p in programs if p.suite.startswith("retryable_reads/")]
        self.assertEqual(len(grids), 32)
        for p in grids:
            install, disable = [s for s in p.steps if model.CONTROL in s.rules]
            self.assertEqual(install.request["command"]["data"]["failCommands"], ["find"])
            self.assertEqual(p.position, int(not p.retry_reads))
            self.assertEqual(p.owner, "client0" if p.retry_reads else "client1")
            self.assertEqual(disable.expect.fields["reply"].fields["count"].delta,
                             install.request["command"]["mode"]["times"])
        disabled, = [p for p in programs if p.suite == "unified/poc-retryable-reads" and not p.retry_reads]
        self.assertEqual(disabled.owner, "client0")
        self.assertEqual(disabled.steps[0].request, {"api": "mongoc_client_new", "clientSlot": 1,
                                                    "defaultClient": True})
        self.assertNotIn("clientSlot", disabled.steps[-2].request)

    def test_crud_errors_keep_the_dispatch_result_and_stored_effect_independent(self):
        plans = [p for p in self.plans if p.suite.startswith(server_crud.PREFIX)]
        self.assertEqual(len(plans), 9)
        self.assertEqual(list(run.deployments(plans)), [(fail_points.PROFILE, [p]) for p in plans])
        for plan in plans:
            install, off = [s for s in plan.steps if model.CONTROL in s.rules]
            call, = [s for s in plan.steps if server_crud.RULE in s.rules]
            data = install.request["command"]["data"]
            self.assertEqual(data["failCommands"], [call.command])
            self.assertEqual(off.expect.fields["reply"].fields["count"].delta, 1)
            self.assertIs(plan.steps[-2], off)
            read = plan.steps[-1]
            self.assertEqual(read.command, "find")
            start, end = call.expect.fields["attemptEvents"]
            self.assertEqual(start["requestId"].name, end["requestId"].name)
            state = read.expect.fields["rows"]
            database, _ = server_crud.setup(plan.suite.removeprefix(server_crud.PREFIX))
            initial = server_crud.SEED if database else []
            if initial:
                self.assertEqual(plan.steps[1].request["documents"], initial)
                self.assertEqual(plan.steps[1].request["clientSlot"], 1)
                self.assertIs(plan.steps[2], install)
            if "writeConcernError" in data:
                self.assertEqual(end["phase"], "succeeded")
                self.assertEqual(end["reply"].fields["writeConcernError"].fields, data["writeConcernError"])
                self.assertEqual(state, [*initial, {"_id": 10}])
                self.assertFalse(call.expect.fields["exception"]["topLevelError"])
            else:
                self.assertEqual(end["phase"], "failed")
                self.assertEqual(state, initial)
                if "errorCode" in data:
                    self.assertEqual(end["failure"].fields["code"].value, 8)
                else:
                    self.assertFalse(plan.retry_reads)
                    self.assertTrue(end["streamSocket"])
                    self.assertEqual(call.expect.fields["count"], Long(-1))

    def test_count_setup_cannot_invent_initial_data_or_enable_a_retry(self):
        plan = next(p for p in self.plans if p.name == "native-count_socket")
        row = next(r for r in self.rows if r["serverFault"]["history"] == plan.name)
        install, _ = [s for s in plan.steps if model.CONTROL in s.rules]
        op = {"name": "failPoint", "object": "testRunner",
              "arguments": {"client": "client0", "failPoint": install.request["command"]}}
        data = {"initialData": [{"databaseName": "edc-tests", "collectionName": "coll0",
                                 "documents": deepcopy(server_crud.SEED)}],
                "createEntities": [{"client": {"id": "client0", "uriOptions": {"retryReads": False}}}],
                "tests": [{} for _ in range(4)] + [{"operations": [op]}]}
        self.assertEqual(native_links.describe(row, plan, data), row["serverFault"])
        for key in ("initialData", "createEntities"):
            changed = deepcopy(data)
            if key == "initialData":
                changed[key][0]["documents"].pop()
            else:
                changed[key][0]["client"]["uriOptions"]["retryReads"] = True
            with self.assertRaisesRegex(ValueError, "standalone CRUD setup"):
                native_links.describe(row, plan, changed)

    def test_write_concerns_match_the_server_receipt_and_original_operation(self):
        plans = [p for p in self.plans if p.suite.startswith(concern_errors.PREFIX)]
        self.assertEqual(len(plans), 28)
        self.assertEqual(list(run.deployments(plans)), [(fail_points.PROFILE, [p]) for p in plans])
        self.assertEqual(run.selected(model.SUITE, plans[0].name), [plans[0]])
        for plan in plans:
            self.assertEqual(plan.owner, "client0")
            self.assertTrue(all("injectConcern" not in s.request and "beforeConcern" not in s.expect.fields
                                for s in plan.steps))
            setup, disable = [s for s in plan.steps if model.CONTROL in s.rules]
            write, = [s for s in plan.steps if s.request.get("observeServerReplies")]
            replies = write.expect.fields["serverReplies"]
            self.assertEqual(replies[-1]["reply"].fields["writeConcernError"].fields, concern_errors.ERROR)
            self.assertEqual(disable.expect.fields["reply"].fields["count"].delta, 1)
            skip = plan.suite.endswith("/gridfs") and plan.index == 1
            self.assertEqual(setup.request["command"]["mode"], {"skip": 1} if skip else {"times": 1})
            self.assertEqual(len(replies), 1 + int(skip))
        grid = next(p for p in plans if p.suite.endswith("/gridfs") and p.index == 4)
        rename = next(p for p in plans if p.suite.endswith("/db-coll-management") and p.index == 2)
        self.assertEqual((grid.position, rename.position), (0, 1))
        self.assertEqual([s.command for s in rename.steps if s.command in ("configureFailPoint", "renameCollection",
                                                                         "drop")],
                         ["drop", "configureFailPoint", "renameCollection", "configureFailPoint"])

    def test_skipped_chunk_requires_a_success_before_the_file_error(self):
        plan = next(p for p in self.plans if p.suite.endswith("/gridfs") and p.index == 1)
        call = next(s for s in plan.steps if s.request.get("observeServerReplies"))
        expected = call.expect.fields["serverReplies"]
        first = {"name": "insert", "reply": {"ok": 1.0, "n": 1}}
        failed = {"name": "insert", "reply": {**first["reply"], "writeConcernError": concern_errors.ERROR}}
        check(expected, [first, failed], {})
        for changed in ([failed], [failed, first], [first, first], [failed, failed]):
            with self.assertRaises(Violation):
                check(expected, changed, {})

    def test_retryable_writes_measure_actual_attempts(self):
        writes = [p for p in self.plans if any(server_writes.RULE in s.rules for s in p.steps)]
        self.assertEqual(len(writes), 13)
        for plan in writes:
            step, = [s for s in plan.steps if server_writes.RULE in s.rules]
            self.assertTrue(step.request["observeAttempts"] and step.request["observeServerReplies"])
            self.assertNotIn("writeFaults", step.request)
            self.assertNotIn("writeFaultsApplied", step.expect.fields)
            self.assertNotIn("lostWriteReplies", step.expect.fields)
            self.assertNotIn("injected role change", str(step.expect))
            attempts = step.expect.fields["attemptEvents"]
            self.assertEqual([e["commandName"] for e in attempts[::2]],
                             [e["name"] for e in step.expect.fields["events"]])
            for start, end in zip(attempts[::2], attempts[1::2], strict=True):
                self.assertEqual(start["phase"], "started")
                self.assertEqual(start["commandName"], end["commandName"])
                self.assertEqual(start["requestId"].name, end["requestId"].name)
        self.assertFalse(any("onPrimaryTransactionalWrite" in str(p) for p in writes))

    def test_bulk_seed_precedes_install_and_uses_a_separate_majority_client(self):
        for p in self.plans:
            if not any(server_writes.RULE in s.rules for s in p.steps):
                continue
            install = next(i for i, s in enumerate(p.steps) if model.CONTROL in s.rules)
            first = next(s for s in p.steps[install + 1:] if s.command is not None)
            self.assertIn(server_writes.RULE, first.rules)
            if p.suite.endswith("/insertOne-noWritesPerformedError"):
                self.assertEqual(install, 0)
            else:
                prepare, seed = p.steps[:install]
                self.assertEqual(prepare, model.actor())
                self.assertEqual(seed.request["clientSlot"], 1)
                self.assertEqual(seed.request["opts"], {"writeConcern": {"w": "majority"}})
                self.assertEqual(seed.expect.fields["events"][0]["command"].fields["writeConcern"], {"w": "majority"})

    def test_no_writes_performed_must_appear_on_both_failed_attempts(self):
        plan = next(p for p in self.plans if p.suite.endswith("/insertOne-noWritesPerformedError"))
        call = next(s for s in plan.steps if server_writes.RULE in s.rules)
        expected = call.expect.fields["attemptEvents"]
        observed = []
        for number in (11, 12):
            shape = {"commandName": "insert", "requestId": Long(number)}
            reply = {"ok": 0.0, "code": 64, "errmsg": "write failed",
                     "errorLabels": ["NoWritesPerformed", "RetryableWriteError"]}
            observed.extend([{**shape, "phase": "started"}, {**shape, "phase": "failed", "failure": reply}])
        check(expected, observed, {})
        altered = deepcopy(observed)
        altered[1]["requestId"] = Long(12)
        with self.assertRaises(Violation):
            check(expected, altered, {})
        for index in (1, 3):
            altered = deepcopy(observed)
            altered[index]["failure"]["errorLabels"].pop(0)
            with self.assertRaises(Violation):
                check(expected, altered, {})

    def test_dirty_session_setup_does_not_consume_the_first_application_number(self):
        plan = next(p for p in self.plans if p.suite == "unified/poc-sessions")
        self.assertEqual([s.request["api"] for s in plan.steps if s.request.get("clientSlot")],
                         ["mongoc_client_new", "mongoc_collection_insert_one", "mongoc_collection_find_with_opts"])
        controls = [i for i, s in enumerate(plan.steps) if model.CONTROL in s.rules]
        self.assertEqual(plan.steps[controls[0] + 1].request["api"], "mongoc_client_session_get_dirty")
        self.assertEqual(controls[1], len(plan.steps) - 2)

    def test_supplemental_source_names_the_control_actor(self):
        plan = next(p for p in self.plans if p.suite == "unified/poc-retryable-reads" and p.index == 2)
        row = next(r for r in self.rows if r["serverFault"]["history"] == plan.name)
        install = next(s for s in plan.steps if model.CONTROL in s.rules)
        operation = {"name": "failPoint", "object": "testRunner",
                     "arguments": {"client": "client0", "failPoint": install.request["command"]}}
        data = {"tests": [{}, {}, {"operations": [operation]}]}
        self.assertEqual(native_links.describe(row, plan, data), row["serverFault"])
        operation["arguments"]["client"] = "client1"
        with self.assertRaises(ValueError):
            native_links.describe(row, plan, data)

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
            invoke.return_value = [{} for _ in plan.steps]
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
