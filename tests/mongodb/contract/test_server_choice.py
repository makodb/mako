from collections import Counter
from copy import deepcopy
from dataclasses import replace
import unittest

import driver
import run
import sources
import window_target
from mongo80 import server_choice as model, server_routers
from mongo80.terms import Unsupported, Violation, check


class ServerChoice(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("selection_fixtures")
        cls.programs = model.histories(cls.rows)
        cls.program = model.window_program(cls.rows)
        cls.step, = cls.program.steps

    def test_two_editions_and_shared_cases(self):
        self.assertEqual(Counter((r["family"], r["version"]) for r in self.rows),
                         {("selection", "spec"): 88, ("staleness", "spec"): 32, ("staleness", "c"): 30,
                          ("window", "spec"): 8, ("rtt", "spec"): 7})
        self.assertEqual(sum(r["identical"] for r in self.rows), 105)
        self.assertEqual(len({p.name for p in self.programs}), 157)
        self.assertEqual(sum(not r["expected"]["compatible"] for r in self.rows if
                             r["family"] == "staleness"), 11)
        examples = {r["source"]: r for r in self.rows if r["version"] == "spec"}
        for row in self.rows:
            if row["version"] == "c":
                newer = examples[row["source"]]
                self.assertEqual(newer["expected"], row["expected"])
                self.assertFalse(newer["identical"])
            if row["family"] in ("staleness", "selection"):
                self.assertEqual(model.decide(row["input"]), row["expected"])

    def test_invalid_limits_and_no_maximum(self):
        topology = {"type": "ReplicaSetNoPrimary", "servers": []}
        for heartbeat, limit, accepted in ((120000, 130, True), (120000, 129, False), (10000, 89, False),
                                            (10000, 90, True), (50000, -1, True), (50000, 0, False)):
            spec = {"topology_description": topology, "heartbeatFrequencyMS": heartbeat,
                    "read_preference": {"mode": "Nearest", "maxStalenessSeconds": limit}}
            self.assertEqual(model.decide(spec)["compatible"], accepted)
        spec["read_preference"] = {"maxStalenessSeconds": 130}
        self.assertFalse(model.decide(spec)["compatible"])

    def test_inclusive_lag_and_ordered_tag_fallback(self):
        def server(name, role, write, update, zone, rtt):
            return {"address": name, "type": role, "lastWrite": {"lastWriteDate": {"$numberLong": str(write)}},
                    "lastUpdateTime": update, "tags": {"zone": zone}, "avg_rtt_ms": rtt}

        primary = server("p", "RSPrimary", 200000, 200005, "west", 1)
        slow = server("s", "RSSecondary", 120000, 200005, "east", 36)
        fast = server("f", "RSSecondary", 210000, 190000, "west", 20)
        extra = server("e", "RSSecondary", 160000, 190000, "west", 35)
        members = [slow, fast, extra]
        self.assertEqual(model.lag(fast, primary, members, 10000), -10005)
        self.assertEqual(model.lag(slow, None, members, 10000), 100000)
        preference = {"mode": "SecondaryPreferred", "maxStalenessSeconds": 90,
                      "tag_sets": [{"zone": "east"}, {"zone": "west"}, {}]}
        spec = {"heartbeatFrequencyMS": 10000, "read_preference": preference,
                "topology_description": {"type": "ReplicaSetWithPrimary", "servers": [primary, *members]}}
        self.assertEqual(model.decide(spec)["window"], ["s"])
        slow["lastUpdateTime"] += 1
        self.assertEqual(model.decide(spec)["window"], ["e", "f"])
        extra["avg_rtt_ms"] += 1
        self.assertEqual(model.decide(spec), {"compatible": True, "window": ["f"], "suitable": ["e", "f"]})
        spec["deprioritized_servers"] = members
        self.assertEqual(model.decide(spec)["window"], ["p"])
        spec["deprioritized_servers"] = [primary, *members]
        self.assertEqual(model.decide(spec)["window"], ["f"])

    def test_expected_addresses_cannot_enter_adapter_input(self):
        for plan in self.programs:
            request = plan.steps[1].request
            if "selectionFixture" in request:
                self.assertEqual(set(request["selectionFixture"]),
                                 {"servers", "topology", "heartbeat", "mode", "operation", "tags", "maxSeconds"})
        row = deepcopy(next(r for r in self.rows if r["family"] == "selection"))
        row["expected"]["window"] = ["wrong"]
        with self.assertRaises(Unsupported):
            model.selection(row)
        plan = self.programs[0]
        step = plan.steps[1]
        changed = replace(step, request={**step.request, "other": 1})
        with self.assertRaisesRegex(ValueError, "unregistered"):
            driver.invoke_library("unused", replace(plan, steps=(plan.steps[0], changed, plan.steps[2])))

    def test_whole_units_and_fractional_examples(self):
        steps = [p.steps[1] for p in self.programs if "rttFixture" in p.steps[1].request]
        self.assertEqual(Counter(s.request["rttFixture"]["scale"] for s in steps), {1: 3, 1000: 4})
        for step, sample in zip(steps, self.step.expect["averages"], strict=True):
            scaled = step.expect.fields["value"] / step.request["rttFixture"]["scale"]
            check(sample["ms"], scaled, {})
            with self.assertRaises(Violation):
                check(sample["ms"], scaled + 0.001, {})

    def test_pair_weights_and_ties(self):
        self.assertEqual(model.probabilities({"a": 9}), {"a": 1})
        self.assertEqual(model.probabilities({"a": 1, "b": 7, "c": 7}), {"a": 2 / 3, "b": 1 / 6, "c": 1 / 6})
        self.assertEqual(model.probabilities({"a": 0, "b": 7}), {"a": 1, "b": 0})
        bad = deepcopy(next(r for r in self.rows if r["family"] == "window"))
        del bad["expected"]["expected_frequencies"]["a:27017"]
        with self.assertRaises(Unsupported):
            model.expected_window(bad)

    def test_private_schedule_requires_bootstrap_and_exact_inputs(self):
        pair = [server_routers.bootstrap(), self.program]
        self.assertEqual(list(run.deployment_groups(pair)), [(self.program.profile, pair)])
        with self.assertRaises(ValueError):
            list(run.deployment_groups(pair[1:]))
        changed = deepcopy(self.program)
        changed.steps[0].request["windows"][0]["iterations"] += 1
        with self.assertRaises(ValueError):
            list(run.deployment_groups([pair[0], changed]))

    def test_sample_audit_recounts_every_selection(self):
        record = {"live": {"router": 2, "rows": [], "mode": "nearest", "starts": 1}, "windows": [],
                  "averages": [{"name": x["name"], "ms": x["ms"].high} for x in self.step.expect["averages"]]}
        for spec, answer in zip(self.step.request["windows"], self.step.expect["windows"], strict=True):
            loads = {r["address"]: r["operation_count"] for r in spec["mocked_topology_state"]}
            weights = model.probabilities(loads)
            counts = {k: round(v * spec["iterations"]) for k, v in weights.items()}
            counts[max(weights, key=weights.get)] += spec["iterations"] - sum(counts.values())
            record["windows"].append({**answer, "counts": counts})
        self.assertEqual(sum(w["total"] for w in record["windows"]), 22100)
        reports = [{"history": self.program.name, "sample": record}]
        tasks = [self.program]
        passed = [(self.program.name, 1, self.step)]
        self.assertEqual(window_target.summarize(reports, tasks, passed), reports)
        for examples, verdict in ((reports, []), ([], passed), (reports * 2, passed)):
            with self.assertRaises(ValueError):
                window_target.summarize(examples, tasks, verdict)
        counts = record["windows"][0]["counts"]
        counts["a:27017"] += 300
        with self.assertRaisesRegex(ValueError, "count"):
            window_target.summarize(reports, tasks, passed)
        counts["b:27017"] -= 300
        with self.assertRaisesRegex(ValueError, "unverified"):
            window_target.summarize(reports, tasks, passed)
        self.assertEqual(window_target.summarize(reports, tasks, []), reports)
