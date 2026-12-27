from collections import Counter
from copy import deepcopy
from dataclasses import replace
import unittest

import discovery_cases
import driver
import sources
from mongo80 import discovery_phases as model
from mongo80.terms import Long, ObjectId, Unsupported, Violation, check


class DiscoveryPhases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("discovery_fixtures")
        cls.plans = {p.name.removeprefix("driver-library-discovery-"): p for p in model.histories(cls.rows)}

    def test_files_and_distinct_revisions(self):
        active = [r for r in self.rows if r.get("skip") is False]
        self.assertEqual(Counter(r["version"] for r in active), {"spec": 186, "release": 14})
        self.assertEqual(sum(r["equal"] for r in active), 175)
        self.assertEqual(sum(r.get("skip", False) for r in self.rows), 8)
        self.assertEqual(sum(r["cases"] for r in self.rows if r["group"] == "unified"), 54)
        self.assertEqual(sum(r["cases"] for r in self.rows if r["group"] == "integration"), 14)
        self.assertEqual(len(self.plans), 442)
        self.assertEqual(len({p.steps[1].rules[0] for p in self.plans.values()}), 13)
        for spec in (r for r in active if not r["equal"] and r["version"] == "spec"):
            release, = [r for r in active if r["version"] == "release" and r["source"] == spec["source"]]
            self.assertEqual(discovery_cases.comparable(spec)["phases"],
                             discovery_cases.comparable(release)["phases"])

    def test_prefix_is_input_only_and_preserves_bson(self):
        first, second = [self.plans[f"spec-errors-non-stale-network-error-{n}"].steps[1] for n in (1, 2)]
        phases = second.request["discoveryFixture"]["phases"]
        self.assertEqual(first.request["discoveryFixture"]["phases"], phases[:1])
        self.assertEqual(len(phases), 2)
        self.assertTrue(all(set(p) == {"replies", "errors"} for p in phases))
        self.assertEqual(phases[1]["errors"][0]["type"], "network")
        version = phases[0]["replies"][0]["hello"]["topologyVersion"]
        self.assertIs(type(version["counter"]), Long)
        self.assertEqual(version["processId"], ObjectId(bytes(11) + b"\x01"))
        for p in self.plans.values():
            self.assertNotIn("outcome", repr(p.steps[1].request))

    def test_null_version_and_generation_are_observable(self):
        step = self.plans["spec-errors-non-stale-network-error-2"].steps[1]
        value = {"topologyType": "ReplicaSetNoPrimary", "setName": "rs", "logicalSessionTimeoutMinutes": None,
                 "servers": {"a:27017": {"type": "Unknown", "pool": {"generation": 1}, "topologyVersion": None}}}
        description = step.expect.fields["description"]
        check(description, value, {})
        for bad in ({"topologyVersion": {}}, {"pool": {"generation": 0}}, {"type": "RSPrimary"}):
            copy = deepcopy(value)
            copy["servers"]["a:27017"].update(bad)
            with self.assertRaises(Violation):
                check(description, copy, {})
        value["servers"]["b:27017"] = value["servers"]["a:27017"]
        with self.assertRaises(Violation):
            check(description, value, {})

    def test_diagnostics_cannot_be_omitted(self):
        errors = [s for r in self.rows for p in r.get("phases", [])
                  for s in p["outcome"].get("servers", {}).values() if "error" in s]
        self.assertEqual(len(errors), 15)
        for row in errors:
            match = model.description(row).fields["error"]
            check(match, "driver: " + row["error"] + ", details", {})
            with self.assertRaises(Violation):
                check(match, "", {})

    def test_event_order_identity_and_membership(self):
        row = next(r for r in self.rows if r.get("name") == "spec-monitoring-replica_set_with_removal")
        for phase in row["phases"]:
            expected = model.event_sequence(phase["outcome"])
            actual = deepcopy(phase["outcome"]["events"])
            for event in actual:
                doc, = event.values()
                doc["topologyId"] = ObjectId(bytes(12))
                if "topology_description_changed_event" in event:
                    doc["newDescription"]["servers"].reverse()
            check(expected, actual, {})
            with self.assertRaises(Violation):
                check(expected, actual[:-1], {})
            with self.assertRaises(Violation):
                check(expected, actual[::-1], {})
            last, = actual[-1].values()
            last["topologyId"] = ObjectId(b"1" * 12)
            with self.assertRaises(Violation):
                check(expected, actual, {})

    def test_undeclared_fixture_cannot_reach_the_adapter(self):
        plan = next(iter(self.plans.values()))
        second = plan.steps[1]
        request = deepcopy(second.request)
        request["discoveryFixture"]["uri"] = "mongodb://localhost"
        with self.assertRaisesRegex(ValueError, "unregistered"):
            driver.invoke_library(None, replace(plan, steps=(plan.steps[0], replace(second, request=request),
                                                            plan.steps[2])))
        with self.assertRaises(Unsupported):
            model.inputs({"applicationErrors": [{"type": "unknown"}]})
        with self.assertRaises(Unsupported):
            model.bson({"$unknown": 1})
