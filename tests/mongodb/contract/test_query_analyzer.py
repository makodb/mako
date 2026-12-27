import unittest

import contract
from mongo80 import query_analyzer as qa
from mongo80.terms import Long, Violation, check


class ConfigurationTests(unittest.TestCase):
    def test_rate_state_and_disabled_transition(self):
        plan = qa.changes("offline", "replica")
        enabled, reduced, maximum, off = plan.steps[-4:]
        first = {"ok": 1, "newConfiguration": qa.full(5.0)}
        check(enabled.expect, first, {})
        with self.assertRaises(Violation):
            check(enabled.expect, {**first, "oldConfiguration": qa.full(3)}, {})
        for s, previous, current in ((reduced, 5, qa.full(0.5)), (maximum, 0.5, qa.full(50)),
                                     (off, 50, qa.OFF)):
            result = {"ok": 1, "newConfiguration": current, "oldConfiguration": qa.full(previous)}
            check(s.expect, result, {})
            with self.assertRaises(Violation):
                check(s.expect, {**result, "oldConfiguration": qa.full(9)}, {})
            with self.assertRaises(Violation):
                check(s.expect, {**result, "newConfiguration": qa.full(previous)}, {})

    def test_invalid_configuration_never_replaces_previous_one(self):
        cases = [h for h in qa.histories() if h.name.startswith("sampler_bad_")]
        self.assertEqual(len(cases), 6)
        for case in cases:
            bad, after = case.steps[-2:]
            check(bad.expect, {"ok": 0, "code": 72, "errmsg": "invalid options"}, {})
            with self.assertRaises(Violation):
                check(bad.expect, {"ok": 1}, {})
            check(after.expect, {"ok": 1, "oldConfiguration": qa.full(1.5), "newConfiguration": qa.OFF}, {})
        rejected = [h for h in qa.histories() if h.name.startswith("sampler_reject_") or h.name == "sampler_ignore"]
        self.assertEqual(len(rejected), 3)
        for h in rejected:
            bad, after = h.steps[-2:]
            check(bad.expect, {"ok": 0, "code": 72, "errmsg": "invalid options"}, {})
            with self.assertRaises(Violation):
                check(bad.expect, {"ok": 0, "code": 2, "errmsg": "wrong code"}, {})
            active = qa.full(4.0 if bad.review else 2.0)
            reply = {"ok": 1, "oldConfiguration": active, "newConfiguration": qa.OFF}
            check(after.expect, reply, {})
            if bad.review:
                check(bad.review.expect, reply, {})
                with self.assertRaises(Violation):
                    check(bad.expect, reply, {})

    def test_reset_blocks_stale_full_configuration(self):
        for rename in (False, True):
            s = qa.Sampling("test")
            before = s.ns
            s.configure(qa.full(5.0))
            s.reset(rename)
            self.assertEqual(s.ns != before, rename)
            self.assertIsNone(s.rate)
            s.configure(qa.full(9.0))
            step = s.m.steps[-1]
            self.assertEqual(step.request[qa.COMMAND], s.ns)
            expected = {"ok": 1, "newConfiguration": qa.full(9.0)}
            check(step.expect, expected, {})
            check(step.expect, {**expected, "oldConfiguration": qa.OFF}, {})
            with self.assertRaises(Violation):
                check(step.expect, {**expected, "oldConfiguration": qa.full(5.0)}, {})

    def test_namespace_selector_has_a_separate_required_rule(self):
        s = qa.Sampling("test")
        s.empty("namespace")
        s.empty("ns")
        required, disputed = s.m.steps[-2:]
        self.assertIsNone(required.review)
        self.assertIsNone(disputed.review)
        with self.assertRaises(Violation):
            check(required.expect, {"ok": 0}, {})
        with self.assertRaises(Violation):
            check(disputed.expect, {"ok": 0}, {})
        for step in (required, disputed):
            check(step.expect, {"ok": 1, "cursor": {"id": Long(0), "firstBatch": [], "ns": "admin.$cmd.aggregate"}}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "cursor": {"id": Long(0), "firstBatch": [{}],
                                                       "ns": "admin.$cmd.aggregate"}}, {})

    def test_history_set_and_driver_coverage(self):
        all_plans = contract.compile_plans("query-analyzer")
        self.assertEqual({p.profile for p in all_plans}, {"replica", "standalone", "router", "secure-replica"})
        client, = [p for p in all_plans if p.name.startswith("driver-sampler_")]
        self.assertEqual(client.profile, "router")
        self.assertEqual(sum(s.command == qa.COMMAND for s in client.steps), 4)

    def test_monitor_can_read_but_only_administrators_can_change_this_namespace(self):
        plan = qa.permissions()
        changes = [s for s in plan.steps if s.command == qa.COMMAND]
        self.assertEqual([s.expect.fields["success"] for s in changes], [True, False, False, True, True])
        self.assertEqual([s.expect.fields["success"] for s in plan.steps if s.command == "aggregate"],
                         [False, True])
        reply = changes[3].expect.fields["reply"]
        expected = {"ok": 1, "oldConfiguration": qa.full(4), "newConfiguration": qa.full(1)}
        check(reply, expected, {})
        for invalid in (9, 10):
            with self.assertRaises(Violation):
                check(reply, {**expected, "oldConfiguration": qa.full(invalid)}, {})
