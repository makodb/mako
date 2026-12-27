from copy import deepcopy
from dataclasses import replace
from urllib.parse import parse_qs, urlparse
import unittest

import contract
import driver
import published_topology
import sources
from mongo80 import apm, replica, topology_events as model
from mongo80.terms import ObjectId, Violation, check


class TopologyEvents(unittest.TestCase):
    def test_every_published_lifecycle_has_a_discovery_uri(self):
        cases = list(contract.compile_plans("topology-events"))
        self.assertEqual(cases, model.histories())
        self.assertEqual(len(cases), 3)
        ports = {"standalone": 11001, replica.ROUTERS: (11001, 11002), replica.VOTERS: (11001, 11002, 11003)}
        for plan in cases:
            uri = driver.connection_string(ports[plan.profile], plan, None)
            self.assertEqual(parse_qs(urlparse(uri).query)["directConnection"], ["false"])
            count = plan.steps[3].request["count"]
            self.assertEqual(urlparse(uri).netloc.count(",") + 2, count)
            self.assertEqual(len(list(apm.getters(plan.steps[-1]))), (count + 1) * 3 + 2)
            bad = replace(plan, direct=True)
            with self.assertRaises(ValueError):
                driver.connection_string(ports[plan.profile], bad, None)
            with self.assertRaises(ValueError):
                contract.validate([bad], contract.rulebook(), "client")
        rows = [r for r in sources.rows("unified") if r["suite"].endswith(model.LIFECYCLE + ".json")]
        self.assertEqual({r.get("history") for r in rows}, {"driver-balanced-lifecycle", *(p.name for p in cases)})

    def test_open_to_close_checks_order_and_identity(self):
        oid = ObjectId(bytes(range(12)))
        before = model.CHANGE + "previous_description"
        after = model.CHANGE + "new_description"
        for profile, states in (
                ("standalone", ["Unknown", "Unknown", "Single", "Unknown"]),
                (replica.ROUTERS, ["Unknown", "Unknown", "Sharded", "Sharded", "Unknown"]),
                (replica.VOTERS, ["Unknown", "ReplicaSetNoPrimary", "ReplicaSetNoPrimary", "ReplicaSetWithPrimary",
                                  "ReplicaSetWithPrimary", "Unknown"])):
            expected = model.notifications(profile)
            events = [{model.FIRST: oid}]
            events.extend({model.CHANGE + "topology_id": oid, before: x, after: y}
                          for x, y in zip(states, states[1:]))
            events.append({model.LAST: oid})
            check(expected, events, {})
            for bad in (events[1:], events[:-1], events[:-2] + events[-1:], events[:2] + events[1:],
                        [*events[:-1], {model.LAST: ObjectId(b"x" * 12)}]):
                with self.assertRaises(Violation):
                    check(expected, bad, {})
            for index, key in ((1, before), (2, before), (-2, after)):
                broken = deepcopy(events)
                broken[index][key] = "unrelated"
                with self.assertRaises(Violation):
                    check(expected, broken, {})

    def test_audit_rejects_wrong_source_transition(self):
        transition = model.notifications("standalone")[-2]
        expected = {"previousDescription": {"type": "Single"}, "newDescription": {"type": "Unknown"}}
        published_topology.lifecycle_event({"topologyDescriptionChangedEvent": expected}, transition)
        for wrong in ({"topologyClosedEvent": {}}, {"topologyDescriptionChangedEvent": {
                **expected, "newDescription": {"type": "Single"}}}):
            with self.assertRaises(ValueError):
                published_topology.lifecycle_event(wrong, transition)
