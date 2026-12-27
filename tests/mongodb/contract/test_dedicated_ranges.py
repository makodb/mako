from dataclasses import replace
import unittest

import contract
import run
from mongo80 import dedicated, dedicated_ranges as model, owners, replica
from mongo80.terms import Long, Unsupported, Violation, check


class DrainingChunks(unittest.TestCase):
    def test_total_includes_internal_ranges_and_excludes_remote_owners(self):
        measure, reply = model.pending("shop")
        self.assertEqual(measure.request, {"count": "chunks", "query": {"shard": "config"}, "$db": "config"})
        env = {}
        check(measure.expect, {"n": Long(4), "ok": 1}, env)
        counts = {"chunks": 4, "dbs": 1, "jumboChunks": 0, "collectionsToMove": 0}
        active = {"state": "ongoing", "remaining": counts, "dbsToMove": ["shop"], "ok": 1}
        check(reply.expect, active, env)
        for value in (-1, 0, 1.0, True):
            with self.assertRaises(Violation):
                check(measure.expect, {"n": value, "ok": 1}, {})
        for delta in ({"chunks": 2}, {"chunks": 5}, {"chunks": 4.0}, {"dbs": 0},
                      {"jumboChunks": 1}, {"collectionsToMove": 1}):
            with self.assertRaises(Violation):
                check(reply.expect, {**active, "remaining": {**counts, **delta}}, env)
        for delta in ({"state": "completed"}, {"collectionsToMove": ["shop.items"]}, {"dbsToMove": []}):
            with self.assertRaises(Violation):
                check(reply.expect, {**active, **delta}, env)

    def test_draining_reason_does_not_erase_the_size_obligation(self):
        step = model.violation("shop.items")
        reply = {"balancerCompliant": False, "firstComplianceViolation": "draining", "ok": 1, "chunkSize": Long(128)}
        check(step.expect, reply, {})
        check(step.review.expect, reply, {})
        check(step.expect, {**reply, "chunkSize": 128.0}, {})
        with self.assertRaises(Violation):
            check(step.review.expect, {**reply, "chunkSize": 128.0}, {})
        for delta in ({"firstComplianceViolation": "chunksImbalance"}, {"balancerCompliant": True},
                      {"chunkSize": 128.25}, {"chunkSize": 127}):
            with self.assertRaises(Violation):
                check(step.expect, {**reply, **delta}, {})

    def test_persistent_drain_then_recheck_the_stopped_balancer(self):
        for restart, cases in ((False, model.histories()), (True, model.recovery())):
            for shared, plan in zip((False, True), cases, strict=True):
                commands = [s.command for s in plan.steps]
                begin, count = commands.index(dedicated.COMMAND), commands.index("count")
                self.assertLess(commands.index("balancerStop"), begin)
                self.assertEqual(commands[count-1:count+2], ["balancerStatus", "count", dedicated.COMMAND])
                self.assertEqual(sum(s.reopen_before for s in plan.steps[begin:count]), int(restart))
                if restart:
                    ready, = [s for s in plan.steps if s.reopen_before]
                    self.assertEqual(ready.preserve, ("partitionId",))
                self.assertEqual(commands.count("drop"), int(not shared))
                if shared:
                    self.assertEqual(commands[-1], "balancerCollectionStatus")
                    self.assertEqual(commands[count:].count("update"), 2)
                    self.assertNotIn("balancerStart", commands)
                else:
                    self.assertLess(commands.index("drop"), commands.index("movePrimary"))
                    self.assertLess(commands.index("movePrimary"), commands.index("balancerStart"))
                    self.assertEqual(commands.count(dedicated.COMMAND), 4)
        with self.assertRaises(Unsupported):
            model.program(1)

    def test_only_exact_isolated_pair_schedules_are_accepted(self):
        setup = owners.bootstrap()
        plans = [*model.histories(), *model.recovery()]
        self.assertEqual(list(run.deployment_groups([setup, *plans])),
                         [(replica.SHARDS, [setup, plan]) for plan in plans])
        for plan in plans:
            altered = replace(plan, steps=tuple(s for s in plan.steps if s.command != "count"))
            with self.assertRaisesRegex(ValueError, "two-shard|maintenance"):
                contract.validate([altered], contract.rulebook())
