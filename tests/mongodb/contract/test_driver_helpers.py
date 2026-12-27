from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import Mock

import contract
import helper_links
import helper_target
import obligations
import run
import sources
from mongo80 import driver_helpers as model, grid_retries, server_faults, server_routers
from mongo80.terms import Binary, Long, Violation, check


class DriverHelpers(unittest.TestCase):
    def test_sharded_transaction_uses_setup_cluster_time(self):
        step, = model.interrupted().steps
        self.assertEqual(step.request["initialData"], {
            "writeConcern": {"w": "majority"}, "advanceClusterTime": True})
        initial = {"clusterTime": 42, "signature": {}}
        session = Mock(cluster_time={"clusterTime": 43})
        self.assertTrue(helper_target.advance_after_setup(session, initial))
        session.advance_cluster_time.assert_called_once_with(initial)
        for seed, clock in ((None, initial), ({}, initial), (initial, None), (initial, {"clusterTime": 41})):
            with self.assertRaises(Violation):
                helper_target.advance_after_setup(Mock(cluster_time=clock), seed)
        with self.assertRaises(Violation):
            check(step.expect["clusterTimeAdvanced"], False, {})

    def test_unexpected_error_identifies_phase_without_payloads(self):
        error = ValueError("withheld connection details")
        error.code = 26
        self.assertEqual(str(helper_target.diagnostic("readback", error)), "helper readback raised ValueError (26)")
        error.code = "untrusted error code"
        self.assertEqual(str(helper_target.diagnostic("commit", error)), "helper commit raised ValueError")

    def test_interrupted_aliases_share_only_the_public_error(self):
        program = model.interrupted()
        rows = set()
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            if row.get("publicHelper", {}).get("history") != program.name:
                continue
            rows.add((row["suite"], row["testIndex"]))
            site, = [s for s in entry["sites"] if "helperHistory" in s]
            self.assertEqual(site["path"], "/tests/0/operations/3/expectError")
            self.assertEqual(site["helperHistory"], program.name)
            self.assertNotIn(program.name, [row["history"], row["serverFault"]["history"]])
            fallback = {k: v for k, v in row.items() if k != "publicHelper"}
            self.assertEqual(obligations.disposition(fallback, site), ("partial", "statementLabels"))
        self.assertEqual(rows, {(s + ".json", 0) for s in (server_routers.BODY, server_routers.RUNNER)})
        plans = run.selected(model.SUITE, program.name)
        self.assertEqual(plans, [server_routers.bootstrap(), program])
        for ports in (1201, (1201,), (1201, 1201), (1201, True), (1201, 65536), (0, 1201)):
            with self.assertRaises(ValueError):
                helper_target.observe(ports, program)

    def test_public_exception_is_independent_of_the_events(self):
        step, = model.interrupted().steps
        expected = step.expect
        error = {"code": 11601, "codeName": "Interrupted", "labels": []}
        check(expected["exception"], error, {})
        for invalid in ({"code": 2}, {"codeName": None}, {"labels": ["TransientTransactionError"]},
                        {"labels": ["UnknownTransactionCommitResult"]}):
            with self.assertRaises(Violation):
                check(expected["exception"], {**error, **invalid}, {})
        session = {"lsid": {"id": Binary(bytes(16), 4)}, "txnNumber": Long(1), "autocommit": False}
        events = [{"router": 2, "databaseName": "transaction-tests", "command": {
            **session, "insert": "test", "documents": [{"_id": i}], "ordered": True}} for i in (3, 4)]
        events[0]["command"]["startTransaction"] = True
        events.append({"router": 2, "databaseName": "admin", "command": {
            **session, "commitTransaction": 1, "recoveryToken": {}}})
        check(expected["events"], events, {})
        for invalid in ({"router": 1}, {"command": {**events[-1]["command"], "txnNumber": Long(2)}}):
            with self.assertRaises(Violation):
                check(expected["events"], [*events[:2], {**events[-1], **invalid}], {})
        with self.assertRaises(Violation):
            check(expected["documents"], [{"_id": i} for i in range(1, 5)], {})

    def test_independent_private_process_per_download(self):
        plans = contract.compile_plans(model.SUITE)
        groups = list(run.deployments(run.selected(model.SUITE, None)))
        observed = []
        for _, group in groups:
            calls = [p for p in group if type(p) is model.Program]
            self.assertTrue(calls)
            if len(calls) != 1:
                for p in calls:
                    if p.suite == contract.secondary_seeds.SUITE:
                        self.assertTrue(contract.secondary_seeds.registered(p))
                    elif p.suite == contract.srv_rescans.SUITE:
                        self.assertEqual(calls, contract.srv_rescans.histories())
                    elif p.suite == contract.srv_validators.SUITE:
                        self.assertEqual(calls, contract.srv_validators.histories())
                    elif p.suite == contract.cmap_scripts.SUITE:
                        self.assertEqual(len(calls), 26)
                        self.assertEqual({v.suite for v in calls}, {contract.cmap_scripts.SUITE})
                        self.assertFalse(p.steps[0].request["integration"])
                        self.assertNotIn("install", p.steps[0].request)
                    else:
                        self.assertIn(p.suite, contract.catalog_enumeration.SUITES)
            observed.extend(p.name for p in calls)
        self.assertCountEqual(observed, [h.name for h in plans])
        downloads = [p for p in plans if p.suite.startswith(grid_retries.SUITE)]
        self.assertEqual(len(downloads), 19)
        for profile, group in groups:
            program = group[-1]
            if program not in downloads:
                continue
            self.assertEqual(len(group), 2)
            if profile == server_faults.PROFILE:
                self.assertEqual(group[0], server_faults.bootstrap())
                self.assertEqual(program.steps[0].request["off"], server_faults.OFF)
            else:
                self.assertEqual(profile, "replica")
                self.assertNotIn("install", program.steps[0].request)
            with self.assertRaises(ValueError):
                helper_target.observe(1, replace(program, index=999))

    def test_public_operation_never_credits_the_c_composition_or_control(self):
        total, disabled = 0, 0
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            if not row["suite"].startswith(grid_retries.SUITE) or "publicHelper" not in row:
                continue
            fallback = {k: v for k, v in row.items() if k != "publicHelper"}
            for site in entry["sites"]:
                if site.get("basis") != "publicHelper":
                    self.assertNotIn("helperHistory", site)
                    continue
                total += 1
                disabled += int(site["subject"] == "createEntities")
                self.assertIn(site["subject"], ("createEntities", "downloadByName"))
                self.assertEqual(site["helperHistory"], row["publicHelper"]["history"])
                self.assertNotEqual(site["helperHistory"], row["history"])
                self.assertEqual(obligations.disposition(fallback, site)[0], "partial")
                wrong = deepcopy(entry)
                wrong["sites"][entry["sites"].index(site)]["helperHistory"] = row["history"]
                with self.assertRaises(ValueError):
                    obligations.check_case(row, wrong)
            other = deepcopy(row)
            other["publicHelper"]["paths"].clear()
            with self.assertRaises(ValueError):
                helper_links.selected(other)
        self.assertEqual((total, disabled), (21, 4))

    def test_new_helpers_do_not_supply_the_original_c_events(self):
        names = {p.name for p in [model.causal_drop(), *(model.rename(i) for i in (2, 5)),
                                  *(model.concern(i) for i in range(2, 6))]}
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            name = row.get("publicHelper", {}).get("history")
            if name not in names:
                continue
            names.remove(name)
            site, = [s for s in entry["sites"] if "helperHistory" in s]
            self.assertEqual((site["status"], site["helperHistory"]), ("modeled", name))
            self.assertIn(site["kind"], ("success", "error"))
            fallback = {k: v for k, v in row.items() if k != "publicHelper"}
            self.assertEqual(obligations.disposition(fallback, site)[0], "partial")
        self.assertFalse(names)

    def test_literal_identifier_and_post_error_effects_are_observable(self):
        step, = model.rename(5).steps
        check(step.expect["result"], "missing", {})
        with self.assertRaises(Violation):
            check(step.expect["result"], "success", {})
        update = step.expect["events"][0]["command"].fields["updates"][0].fields
        self.assertEqual(update["q"], {"_id": {"$eq": step.request["arguments"]["id"]}})
        check(step.expect["files"], step.request["seed"]["fs.files"], {})
        for index in range(2, 6):
            step, = model.concern(index).steps
            check(step.expect["result"], {"writeConcern": 79}, {})
            with self.assertRaises(Violation):
                check(step.expect["result"], {"code": 79}, {})
            with self.assertRaises(Violation):
                if index == 2:
                    check(step.expect["indexes"], ["_id_", "x_1"], {})
                else:
                    check(step.expect["files"], step.request["seed"]["fs.files"], {})

    def test_no_partial_bytes_or_chunk_read_after_terminal_failure(self):
        for case in model.grid_cases():
            step, = model.download(case).steps
            expect = step.expect
            success = case.count == 0 or case.enabled and case.count == 1
            check(expect["bytes"], Binary(b"\x11" if success else b""), {})
            with self.assertRaises(Violation):
                check(expect["bytes"], Binary(b"\x11\x11"), {})
            self.assertEqual([e["command"].fields["find"] for e in expect["events"]],
                             ["fs.files"] * (1 + int(case.enabled and bool(case.count))) + ["fs.chunks"] * success)
            if not case.enabled:
                with self.assertRaises(Violation):
                    check(expect["clients"], [False], {})
                with self.assertRaises(Violation):
                    check(expect["clients"], [True, True], {})
            if case.count:
                env = {}
                check(expect["install"], {"ok": 1, "count": 9}, env)
                check(expect["off"], {"ok": 1, "count": 9 + case.count}, env)
                with self.assertRaises(Violation):
                    check(expect["off"], {"ok": 1, "count": 9}, env)
