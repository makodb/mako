from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import run
import wire
from mongo80 import observed_queries as samples, replica
from mongo80.terms import Binary, Long, Millis, Violation, check


def uid(i):
    return Binary(bytes([i]) * 16, 4)


def batch(*rows):
    return {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate", "firstBatch": list(rows)}}


class QuerySampleTests(unittest.TestCase):
    def setUp(self):
        self.plan = samples.observe()
        self.read, self.write = [s for s in self.plan.steps if samples.WORKLOAD.intersection(s.rules)]
        row, = self.read.expect.fields["cursor"].fields["firstBatch"]
        self.env = {row.fields["collectionUuid"].name: uid(1)}
        self.result = {"_id": uid(2), "ns": row.fields["ns"], "collectionUuid": uid(1), "cmdName": "find",
                       "cmd": {"filter": {"x": 7}}, "expireAt": Millis(20000)}

    def test_idempotent_workload_with_unpredictable_sample_choice(self):
        read, write = [s for s in self.plan.steps if s.command in ("find", "update")]
        rows = {"ok": 1, "cursor": {"id": Long(0), "ns": self.result["ns"], "firstBatch": [{"_id": 1, "x": 7}]}}
        with patch.object(wire.time, "sleep"), patch.object(
                wire, "observe", side_effect=[batch(), rows, batch(self.result)]) as obs:
            wire.exchange(None, 8, self.read, self.env, workload=read)
            self.assertEqual([c.args[2] for c in obs.call_args_list], [self.read, read, self.read])
        change = {"ok": 1, "n": 1, "nModified": 1}
        with patch.object(wire.time, "sleep"), patch.object(
                wire, "observe", side_effect=[batch(), change]), self.assertRaises(Violation):
            wire.exchange(None, 10, self.write, self.env, workload=write)
        with self.assertRaises(ValueError):
            wire.exchange(None, 8, self.read, self.env, workload=write)

    def test_record_identity_command_and_filter_are_not_optional(self):
        for diff in ({"_id": uid(1)}, {"ns": "other.docs"}, {"collectionUuid": uid(3)}, {"cmdName": "count"},
                     {"cmd": {}}, {"cmd": {"filter": {"x": 1}}}, {"expireAt": Long(33)}):
            with self.assertRaises(Violation):
                check(self.read.expect, batch({**self.result, **diff}), self.env)
            self.assertNotIn("sample_find", self.env)
        check(self.read.expect, batch(self.result), self.env)
        write = {**self.result, "cmdName": "update"}
        with self.assertRaises(Violation):
            check(self.write.expect, batch(write), self.env)
        check(self.write.expect, batch({**write, "_id": uid(3)}), self.env)

    def test_known_sample_distinguishes_ns_from_namespace(self):
        short, both = [s for s in self.plan.steps if "sampler.spelling" in s.rules]
        self.env.update(sample_find=uid(2), expires=Millis(20000))
        self.assertEqual(short.review.rule, "sampler.ns_example")
        self.assertEqual(short.request["pipeline"][0][samples.STAGE], {"ns": self.result["ns"] + "_other"})
        check(short.expect, batch(self.result), self.env)
        check(short.review.expect, batch(), {})
        check(both.expect, batch(), {})
        for expected, wrong in ((short.expect, batch()), (short.review.expect, batch(self.result)),
                                (both.expect, batch(self.result))):
            with self.assertRaises(Violation):
                check(expected, wrong, self.env)

    def test_retention_uses_both_clocks_and_preserves_expiring_identity(self):
        steps = samples.observe(True).steps
        initial, expiry, elapsed = [s for s in steps if s.command == "hello"]
        purge, = [s for s in steps if "sampler.purge" in s.rules]
        self.env.update(sample_find=uid(2), expires=Millis(20000))
        check(initial.expect, {"ok": 1, "localTime": Millis(3000)}, self.env)
        check(purge.expect, batch(), self.env)
        with self.assertRaises(Violation):
            check(purge.pending, batch({**self.result, "_id": uid(4)}), self.env)
        for s, clock in ((expiry, 20000), (elapsed, 3000 + samples.TTL * 1000)):
            check(s.expect, {"ok": 1, "localTime": Millis(clock)}, self.env)
            with self.assertRaises(Violation):
                check(s.expect, {"ok": 1, "localTime": Millis(clock - 1)}, self.env)

    def test_only_a_bounded_private_schedule_can_enable_workload_repetition(self):
        altered = tuple(replace(s, request={**s.request, "updates": []}) if s.command == "update" else s
                        for s in self.plan.steps)
        for bad in [replace(self.plan, profile="replica"), replace(self.plan, steps=altered)]:
            with self.assertRaisesRegex(ValueError, "sampl"):
                contract.validate([bad], contract.rulebook())
        init = samples.bootstrap()
        self.assertEqual(run.selected("query-samples", self.plan.name), [init, self.plan])
        self.assertEqual(list(run.deployments([init, self.plan])), [(replica.SAMPLING, [init, self.plan])])
        self.assertNotIn(self.plan, contract.compile_plans("fast"))
