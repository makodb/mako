from collections import Counter
from dataclasses import replace
import unittest

import contract
import driver_tail
import sources
from mongo80 import discovery_roles as model
from mongo80.terms import Unsupported


def topology(kind, *roles):
    return {"topologyType": kind, "servers": {f"s{n}": {"type": role} for n, role in enumerate(roles)}}


class DiscoveryRoles(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        rows = sources.rows("discovery_fixtures")
        cls.samples = list(model.states(rows))
        cls.ps = {p.name: p for p in contract.local_cases()["library"]}

    def test_representatives_include_effective_compatibility(self):
        basic = set()
        full = set()
        for name, fixture, td in self.samples:
            key = td["topologyType"], tuple(sorted(s["type"] for s in td["servers"].values())), td.get("compatible")
            basic.add(key)
            full.add((*key, model.incompatible(fixture, td)))
        self.assertEqual((len(basic), len(full), len(self.samples)), (51, 55, 55))
        self.assertEqual(sum(k[-1] for k in full), 11)
        self.assertEqual({k[0] for k in full}, set(model.phases.TYPES))
        self.assertEqual(sum(p.startswith("driver-library-members-") for p in self.ps), 55)

    def test_unknown_possible_primary_and_arbiter(self):
        for td in (topology("Unknown", "Standalone"), topology("Single", "Unknown"),
                   topology("ReplicaSetNoPrimary", "PossiblePrimary", "RSArbiter", "RSGhost"),
                   topology("Sharded", "Unknown")):
            self.assertFalse(any(c.expect.fields["value"] for _, c in model.queries(td)))
        for td in (topology("Single", "RSArbiter"), topology("LoadBalanced", "LoadBalancer"),
                   topology("Sharded", "Mongos", "Unknown")):
            self.assertTrue(all(c.expect.fields["value"] for _, c in model.queries(td)))
        with self.assertRaises(Unsupported):
            model.available(topology("Unknown"), "primary", tagged=True)

    def test_read_modes(self):
        leader = topology("ReplicaSetWithPrimary", "RSPrimary", "RSArbiter")
        follower = topology("ReplicaSetNoPrimary", "RSSecondary", "RSOther")
        ready = topology("ReplicaSetWithPrimary", "RSPrimary", "RSSecondary")
        yes = lambda td: {name for name, step in model.queries(td) if step.expect.fields["value"]}
        primary = {"default", "primary", "write", "primaryPreferred", "secondaryPreferred", "nearest",
                   "primaryPreferred-tagged", "secondaryPreferred-tagged"}
        self.assertEqual(yes(leader), primary)
        self.assertEqual(yes(follower), {"secondary", "secondaryPreferred", "primaryPreferred", "nearest"})
        self.assertEqual(yes(ready), primary | {"secondary"})

    def test_wire_endpoints_and_omitted_maximum(self):
        td = topology("ReplicaSetWithPrimary", "RSPrimary", "PossiblePrimary")
        for minimum, maximum, bad in [(0, 8, True), (0, 9, False), (29, 30, False), (30, 31, True), (0, None, True)]:
            doc = {"minWireVersion": minimum}
            if maximum is not None:
                doc["maxWireVersion"] = maximum
            probe = {"phases": [{"replies": [{"from": "s0", "hello": doc}]}]}
            self.assertIs(model.incompatible(probe, td), bad)

    def test_unavailable_seed_is_never_readable(self):
        name, fixture, desc = next(row for row in self.samples if "direct_connection_unavailable" in row[0])
        self.assertEqual(fixture["phases"][0]["replies"][0]["hello"], {})
        self.assertEqual(desc["topologyType"], "Single")
        plan = self.ps["driver-library-availability-" + name]
        self.assertEqual(len(plan.steps[2:-2]), 11)
        self.assertTrue(all(step.expect.fields["value"] is False for step in plan.steps[2:-2]))

    def test_alternatives_change_one_predicate_not_the_inputs(self):
        groups = Counter()
        for name, alternate in self.ps.items():
            if not name.endswith("_261"):
                continue
            base = self.ps[name.removesuffix("_261")]
            n = driver_tail.description_difference(base, alternate)
            condition = driver_tail.condition(base, n)
            self.assertEqual(condition.name, name)
            self.assertEqual(condition.expect, alternate.steps[n - 1].expect)
            groups[alternate.steps[n - 1].rules[0]] += 1
        self.assertEqual(groups, {"client.sdam_incompatible": 92, "client.sdam_version_261": 29,
                                  "client.sdam_diagnostic_261": 15, "client.rtt_negative_261": 2,
                                  "client.rtt_disconnect_261": 2})

    def test_a_mismatched_or_changed_call_cannot_authorize_cleanup(self):
        alt = next(p for n, p in self.ps.items() if n.startswith("driver-library-availability-")
                   and n.endswith("-write_261"))
        plan = self.ps[alt.name.removesuffix("_261")]
        values = [dict(s.expect.fields) for s in alt.steps]
        self.assertEqual(driver_tail.diagnose(plan, 3, values, {}), {"condition": alt.name})
        self.assertIsNone(driver_tail.diagnose(plan, 3, values[:-1], {}))
        values[2]["value"] = 0
        self.assertIsNone(driver_tail.diagnose(plan, 3, values, {}))
        for n in (1, 2, 3):
            steps = list(alt.steps)
            steps[n] = replace(steps[n], request={"api": "mongoc_cleanup"})
            with self.assertRaises(ValueError):
                driver_tail.description_difference(plan, replace(alt, steps=tuple(steps)))
