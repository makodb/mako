from copy import deepcopy
import unittest

import contract
import sources
from mongo80 import apm, discovery_logs as model
from mongo80.terms import Long, Unsupported, Violation, check


class DiscoveryLogs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans("discovery-logs")
        cls.vectors = sources.rows("discovery_logs")

    def test_published_schedules_have_distinct_discovery_boundaries(self):
        self.assertEqual(len(self.plans), 2)
        for row, plan in zip(self.vectors, self.plans, strict=True):
            self.assertEqual(model.published(row), plan)
            with self.assertRaises(Unsupported):
                model.published({**row, "expectLogMessages": []})
            active, = (s for s in plan.steps if s.expect.fields.get("discovery"))
            ping, = (s for s in plan.steps if model.OPEN in s.rules)
            self.assertEqual(len(ping.expect.fields["logs"]), 2)
            self.assertEqual(len(ping.expect.fields["callbacks"]), 2)
            if row["suite"] == model.HEARTBEAT:
                self.assertLess(plan.steps.index(active), plan.steps.index(ping))
                self.assertEqual(active.request["api"], "mongoc_client_select_server")
                self.assertEqual(active.expect.fields["logs"], [])
                self.assertEqual(active.expect.fields["callbacks"], [])
                self.assertEqual(ping.expect.fields["discovery"], [])
            else:
                self.assertIs(active, ping)
            observed = [g for g in apm.getters(active) if g.startswith("mongoc_apm_server_")]
            self.assertEqual(len(set(observed)), 9)

    def test_evidence_requires_a_real_non_awaited_heartbeat_and_description_change(self):
        expected = model.notifications()
        beat = "mongoc_apm_server_heartbeat_succeeded_get_"
        server = "mongoc_apm_server_changed_get_"
        events = [{beat + "context": True, beat + "host": True, beat + "duration": Long(17),
                   beat + "awaited": False, beat + "reply": {"ok": 1, "maxWireVersion": 25}},
                  {server + "context": True, server + "host": True, server + "previous_description": "Unknown",
                   server + "new_description": "Standalone"}]
        check(expected, events, {})
        for wrong in ([], events[::-1], events[:1], events + events):
            with self.assertRaises(Violation):
                check(expected, wrong, {})
        for i, key, value in ((0, "duration", Long(-1)), (0, "awaited", True), (0, "host", False),
                              (1, "new_description", "Unknown"), (1, "context", False)):
            altered = deepcopy(events)
            altered[i][(beat, server)[i] + key] = value
            with self.assertRaises(Violation):
                check(expected, altered, {})

    def test_clearing_the_quiet_window_does_not_pass_validation(self):
        plan = deepcopy(next(p for p in self.plans if p.name.endswith(model.HEARTBEAT)))
        step = next(s for s in plan.steps if model.QUIET in s.rules)
        step.request.pop("observeLogs")
        with self.assertRaisesRegex(ValueError, "invalid callback lifetime"):
            contract.validate([plan], contract.rulebook(), "client")

    def test_connection_pool_waits_require_a_public_observer(self):
        sites = {row["suite"]: entry["sites"] for row, entry in zip(sources.rows("unified"),
                 sources.rows("assertions"), strict=True) if row.get("history") in {p.name for p in self.plans}}
        self.assertEqual(len(sites), 2)
        for name, checks in sites.items():
            waits = [c for c in checks if c["subject"] == "waitForEvent"]
            self.assertEqual([c["status"] for c in waits], ["modeled"] * (2 if model.HANDSHAKE in name else 1))
            self.assertTrue(all(("observerHistory" in c) == (model.HANDSHAKE in name) for c in waits))
