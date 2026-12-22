from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import published_selection as audit
import sources
from mongo80 import command_logs as log, replica, selection_logs as model
from mongo80.terms import Long, Unsupported, Violation, check


class SelectionLogs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.vectors = sources.rows("selection_logs")
        cls.plans = {(v["suite"], v["testIndex"]): p for v, p in
                     zip(cls.vectors, contract.compile_plans("selection-logs"), strict=True)}

    def test_only_public_inputs_enter_the_pool_model(self):
        self.assertEqual(len(self.plans), 6)
        for v in self.vectors:
            plan = self.plans[v["suite"], v["testIndex"]]
            self.assertEqual(plan, model.published(v))
            for key in ("expectLogMessages", "expectError", "description"):
                with self.assertRaises(Unsupported):
                    model.published({**v, key: []})
            with self.assertRaises(Unsupported):
                model.published({**v, "count": 1})
            self.assertEqual(plan.steps[:4], tuple(model.open_pool()))
            self.assertEqual(plan.steps[-2:], tuple(model.close_pool()))
            voters = plan.profile == replica.VOTERS
            uri = driver.connection_string((1234, 2345, 3456) if voters else 1234, plan, None)
            self.assertEqual(uri.count("serverSelectionTimeoutMS="), 1)
            self.assertIn("serverSelectionTimeoutMS=2000", uri)
            self.assertIn("heartbeatFrequencyMS=500", uri)
            self.assertEqual("appName=loggingClient" in uri, not voters)
            self.assertEqual("replicaSet=" in uri, voters)

    def test_both_router_client_roles_are_single_router(self):
        vector = next(v for v in self.vectors if v["suite"] == "sharded")
        data = {"createEntities": audit.entities("sharded"), "runOnRequirements": [{"topologies": ["sharded"]}],
                "tests": [{"operations": [
                    {"name": "waitForEvent", "object": "testRunner", "arguments": {
                        "client": "client", "event": {"topologyDescriptionChangedEvent": {}}, "count": 2}},
                    {**vector["operation"], "object": "collection"}]}]}
        self.assertEqual(audit.inputs(data, "sharded", 0), vector)
        for index in (0, 3):
            changed = deepcopy(data)
            changed["createEntities"][index]["client"]["useMultipleMongoses"] = True
            with self.assertRaises(ValueError):
                audit.inputs(changed, "sharded", 0)

    def test_wait_requires_count_and_a_writable_target(self):
        plan = self.plans["replica-set", 0]
        pop = plan.steps[4]
        first = {"type": "ReplicaSetNoPrimary"}
        primary = {"type": "ReplicaSetWithPrimary"}
        observed = {"events": [], "logs": [], "success": True, "topologies": [first] * 3 + [primary],
                    "descriptions": [{"type": "RSPrimary"}]}
        check(pop.expect, observed, {})
        for changed in ({"topologies": [primary] * 3}, {"topologies": [first] * 4},
                        {"descriptions": [{"type": "RSSecondary"}]}, {"success": False}):
            with self.assertRaises(Violation):
                check(pop.expect, {**observed, **changed}, {})

    def test_selected_server_and_operation_id_are_required(self):
        for plan in self.plans.values():
            for s in plan.steps:
                if model.CHOSEN not in s.rules:
                    continue
                start, selected = (row["calls"][log.DATA] for row in s.expect.fields["logs"])
                args = {"operation": s.command, "selector": {}, "topologyDescription": "{}",
                        "operationId": Long(9), "message": model.BEGIN}
                env = {"op": Long(9)}
                check(start, args, env)
                success = {**args, "message": model.SUCCESS, "serverPort": 2345, "serverHost": "localhost"}
                check(selected, success, env)
                for changed in ({"serverPort": 0}, {"serverHost": ""}, {"message": model.BEGIN},
                                {"operationId": Long(10)}, {"selector": None}):
                    with self.assertRaises(Violation):
                        check(selected, {**success, **changed}, env)

    def test_unreachable_tags_fail_only_at_selection(self):
        plan = self.plans["replica-set", 1]
        call, = (s for s in plan.steps if model.REJECT in s.rules)
        observed = deepcopy(call.expect.fields)
        observed["error"] = {"message": "no match", "selectionFailure": True}
        for row, label, more in zip(observed["logs"], [model.BEGIN, model.WAIT, model.FAIL],
                                    [{}, {"remainingTimeMS": Long(1990)}, {"failure": {}}], strict=True):
            row["calls"][log.DATA] = {"message": label, "operation": "find", "topologyDescription": "{}",
                                      "selector": {"mode": "secondary", "tags": [{"nonexistenttag": "a"}]}, **more}
        check(call.expect, observed, {})
        for altered in ({"events": [{"name": "find"}]}, {"success": True},
                        {"error": {"message": "timeout", "selectionFailure": False}},
                        {"logs": observed["logs"][::2]}, {"logs": observed["logs"][::-1]}):
            with self.assertRaises(Violation):
                check(call.expect, {**observed, **altered}, {})
        observed["logs"][1]["calls"][log.DATA]["selector"]["tags"] = []
        with self.assertRaises(Violation):
            check(call.expect, observed, {})

    def test_pool_lifetime_and_roles_cannot_be_reassigned(self):
        plan = self.plans["standalone", 0]
        for altered in (replace(plan, steps=plan.steps[:-1]), replace(plan, steps=plan.steps[1:]),
                        replace(plan, application="other"), replace(plan, profile=replica.VOTERS),
                        replace(plan, steps=plan.steps[:4] + plan.steps[5:])):
            with self.assertRaises(ValueError):
                contract.validate([altered], contract.rulebook(), "client")
