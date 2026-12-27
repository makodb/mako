"""Synthetic counterexamples for the separate programs. No deployment is impersonated."""

from dataclasses import replace
from copy import deepcopy
import json
import unittest

import contract
import contract_export
import prerequisites
from mongo80 import audit_enabled as audit
from mongo80 import retained_reshard as retained
from mongo80.prerequisite import Observation, check_trace
from mongo80.terms import Binary, Long, Step, Unsupported, Violation, check, resolve


class PrerequisiteBook(unittest.TestCase):
    def test_distinct_rules_locked_export_and_absent_from_run_manifest(self):
        prerequisites.verify()
        data = json.loads(prerequisites.export())
        self.assertFalse(data["scheduled"])
        executable = contract_export.parse((contract.sources.SPEC / "histories.sha256").read_text())
        for plan in data["programs"]:
            self.assertNotIn(plan["name"], executable)
        rules = contract.rulebook(prerequisites=True)
        normal = contract.rulebook()
        self.assertFalse(normal.keys() & rules.keys())
        self.assertEqual({c["id"] for c in data["clauses"]}, rules.keys() | prerequisites.WIRE)

    def test_detached_observation_and_wrong_command_cannot_receive_coverage(self):
        plans = prerequisites.programs()
        reserved = contract.rulebook(prerequisites=True)
        normal = contract.rulebook()
        validation = prerequisites.validate
        validation(plans, reserved, normal)
        for broken in (plans + plans[:1],
                       (replace(plans[0], steps=plans[0].steps[1:]), *plans[1:]),
                       tuple(replace(p, steps=tuple(s for s in p.steps if "edition.persist" not in s.rules))
                             for p in plans)):
            with self.assertRaises(ValueError):
                validation(broken, reserved, normal)
        reserved["edition.current"]["commands"] = ["setAuditConfig"]
        with self.assertRaises(ValueError):
            validation(plans, reserved, normal)

    def test_success_and_exclusions_are_explicitly_unscheduled(self):
        entries = {k: {} for k in audit.NAMES}
        counts = prerequisites.describe(entries)
        self.assertFalse(counts["scheduled"])
        for row in entries.values():
            checks = row["prerequisites"]
            self.assertTrue(all(not c["scheduled"] for c in checks))
            self.assertEqual({c["outcome"] for c in checks}, {"ok", "error"})
            for rule in ("edition.strict", "edition.write_concern"):
                self.assertEqual(len([c for c in checks if rule in c["rules"] and c["outcome"] == "error"]), 1)


def sample(plan):
    """Generate synthetic observations from the actions, independently of the expected predicates."""
    events, records = [], []
    state = {}
    for step in plan.steps:
        body = step.request
        source = step.source if type(step) is Observation else "OP_MSG"
        if source == "audit-startup":
            value = {"edition": "enterprise", "started": True, "newLog": True}
            if not body["config"]["auditLog"]["runtimeConfiguration"]:
                state = {"filter": body["config"]["auditLog"]["filter"], "auditAuthorizationSuccess": True}
        elif source == "new-audit-startup":
            value = {"started": False, "loggedConfigurationError": True}
        elif source == "restart":
            value = {"cleanExit": True, "writablePrimary": True}
        elif source == "audit-file":
            value = list(events)
        elif source == "principal":
            role = body["onlyRole"]
            value = {"authenticated": True, "roles": [{"role": role, "db": "admin"}]}
        elif "apiStrict" in body:
            value = {"ok": 0, "code": 323, "codeName": "APIStrictError", "errmsg": "outside API"}
        elif "writeConcern" in body:
            value = {"ok": 0, "code": 72, "errmsg": "unsupported"}
        elif "listCommands" in body:
            value = {"ok": 1, "commands": {name: {"apiVersions": []} for name in audit.NAMES}}
        elif "setAuditConfig" in body:
            state = {k: body[k] for k in ("filter", "auditAuthorizationSuccess")}
            value = {"ok": 1}
        elif "getAuditConfig" in body:
            value = {"ok": 1, **state}
        elif "create" in body or "drop" in body:
            action = next(iter(body))
            ns = body["$db"] + "." + body[action]
            events.append({"atype": action + "Collection", "param": {"ns": ns}, "result": 0})
            value = {"ok": 1}
        elif "logApplicationMessage" in body:
            if plan.name == "enterprise_role" and role == "userAdminAnyDatabase":
                value = {"ok": 0, "code": 13, "errmsg": "unauthorized"}
            else:
                if state["filter"]["atype"] == "applicationMessage":
                    events.append({"atype": "applicationMessage", "param": {"msg": body["logApplicationMessage"]},
                                   "result": 0})
                value = {"ok": 1}
        else:
            raise AssertionError("unexpected action")
        records.append((source, body, value))
    return records


class AuditPredicates(unittest.TestCase):
    def test_each_program_covers_the_whole_trace(self):
        for plan in audit.programs():
            records = sample(plan)
            check_trace(plan, records)
            with self.assertRaises(Unsupported):
                check_trace(plan, records[1:])
            for i, (source, body, value) in enumerate(records):
                for bad in (("other", body, value), (source, {**body, "extra": 1}, value)):
                    with self.assertRaises(Unsupported):
                        check_trace(plan, [*records[:i], bad, *records[i + 1:]])
                with self.assertRaises(Violation):
                    check_trace(plan, [*records[:i], (source, body, None), *records[i + 1:]])

    def test_event_filter_and_flush_boundary(self):
        plan = audit.runtime()
        records = sample(plan)
        i = next(i for i, r in enumerate(records) if r[0] == "audit-file")
        source, body, events = records[i]
        message, create, drop = events
        hidden = {**message, "param": {"msg": audit.HIDDEN}}
        for altered in ([], events[:-1], [message, drop, create], [hidden, create, drop],
                        [message, create, hidden, drop], [message, message, create, drop],
                        [message, {**create, "param": {"ns": "test.other"}}, drop],
                        [message, create, {**drop, "result": 1}]):
            with self.assertRaises(Violation):
                check_trace(plan, [*records[:i], (source, body, altered), *records[i + 1:]])

    def test_no_partial_write_error_and_no_change_after_rejection_or_restart(self):
        plan = audit.runtime()
        records = sample(plan)
        for i, step in enumerate(plan.steps):
            if type(step) is not Step:
                continue
            actual = records[i][2]
            if "apiStrict" in step.request or "writeConcern" in step.request:
                for addition in ({"writeErrors": []}, {"writeConcernError": {}}, {"code": 59}, {"ok": 1}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**actual, **addition}, {})
            elif step.command == "getAuditConfig":
                for addition in ({"filter": {}}, {"auditAuthorizationSuccess": 0}, {"generation": "invalid"}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**actual, **addition}, {})
        self.assertEqual(records[-2][0], "restart")
        self.assertEqual(records[-1][2]["filter"], audit.DDL)

    def test_disabled_or_absent_command_cannot_establish_role_error(self):
        plan = audit.access()
        denial, = [s for s in plan.steps if "edition.role" in s.rules]
        with self.assertRaises(Violation):
            check(denial.expect, {"ok": 0, "code": 59, "errmsg": "unknown"}, {})
        listed = audit.registered()
        for wrong in ({}, {n: {"apiVersions": ["1"]} for n in audit.NAMES}):
            with self.assertRaises(Violation):
                check(listed.expect, {"ok": 1, "commands": wrong}, {})

    def test_clean_control_for_both_incompatible_startup_configurations(self):
        cases = list(audit.conflicts())
        self.assertEqual(len(cases), 2)
        for p in cases:
            clean, conflict = p.steps
            config = conflict.request["config"]
            self.assertTrue(config["auditLog"]["runtimeConfiguration"])
            self.assertTrue(("filter" in config["auditLog"]) != ("setParameter" in config))
            self.assertNotIn("filter", clean.request["config"]["auditLog"])
            self.assertNotIn("setParameter", clean.request["config"])
            for event in ({"started": True}, {"started": False}, {"started": False, "loggedConfigurationError": False}):
                with self.assertRaises(Violation):
                    check(conflict.expect, event, {})
class RetainedMetadata(unittest.TestCase):
    def setUp(self):
        self.plan = retained.history()
        ns = retained.NS
        initial = Binary(bytes(range(16)), 4)
        failed = Binary(bytes(range(1, 17)), 4)
        temp = "sales.system.resharding.private"
        original = {"_id": ns, "uuid": initial, "key": {"code": 1}}
        before = {**original, "reshardingFields": {"uuid": failed, "state": "aborting"}}
        coordinator = {"_id": failed, "ns": ns, "ui": initial, "state": "aborting",
                       "abortReason": {"code": 1}, "tempNs": temp}
        observations = [
            {"uuid": initial, "key": {"code": 1}, "rows": retained.ROWS, "writablePrimary": "p:1"},
            {"reply": {"ok": 0, "code": 1, "errmsg": "donor failed"}, "writablePrimary": "s:2",
             "primaryChangedDuringOperation": True, "recoveryActive": False, "controlsActive": False,
             "catalogEditedByFixture": False},
            [before], [coordinator], {"ok": 1}, [original], [], [], retained.ROWS]
        self.records = []
        for step, value in zip(self.plan.steps, observations, strict=True):
            request = resolve(step.request, {retained.TEMP.name: temp})
            if type(step) is Step and step.command == "find":
                value = {"ok": 1, "cursor": {"ns": request["$db"] + "." + request["find"],
                                             "id": Long(0), "firstBatch": value}}
            source = "OP_MSG" if type(step) is Step else step.source
            self.records.append((source, request, value))
        check_trace(self.plan, self.records)

    def test_requires_a_specific_incident_with_retained_metadata(self):
        for delta in ({"primaryChangedDuringOperation": False}, {"writablePrimary": "p:1"},
                      {"controlsActive": True}, {"recoveryActive": True}, {"catalogEditedByFixture": True},
                      {"reply": {"ok": 1}}, {"reply": {"ok": 0, "code": 0, "errmsg": "not an error"}}):
            records = deepcopy(self.records)
            records[1][2].update(delta)
            self.assertRaises(Violation, check_trace, self.plan, records)
        for i in (2, 3):
            records = deepcopy(self.records)
            records[i][2]["cursor"]["firstBatch"].clear()
            self.assertRaises(Violation, check_trace, self.plan, records)
        other = Binary(bytes(16), 4)
        for delta in ({"_id": other}, {"ui": other}, {"state": "quiesced"}, {"ns": "other.orders"}):
            records = deepcopy(self.records)
            records[3][2]["cursor"]["firstBatch"][0].update(delta)
            self.assertRaises(Violation, check_trace, self.plan, records)

    def test_success_without_cleanup_or_preservation_is_insufficient(self):
        for i in range(5, 9):
            records = deepcopy(self.records)
            records[i][2]["cursor"]["firstBatch"].append({"_id": "unexpected"})
            self.assertRaises(Violation, check_trace, self.plan, records)
        for delta in ({"uuid": Binary(bytes(16), 4)}, {"key": {"v": 1}},
                      {"allowMigrations": False}, {"reshardingFields": {}}):
            records = deepcopy(self.records)
            records[5][2]["cursor"]["firstBatch"][0].update(delta)
            self.assertRaises(Violation, check_trace, self.plan, records)
        records = deepcopy(self.records)
        records[7][1]["filter"]["_id"] = "sales.unrelated"
        self.assertRaises(Unsupported, check_trace, self.plan, records)
        self.assertRaises(Unsupported, check_trace, self.plan, self.records[:5])
