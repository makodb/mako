from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, partition_indexes as model, replica
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class InitialRangeIndexes(unittest.TestCase):
    def test_exact_residency_before_and_after_key_updates(self):
        initial = {"whole": [0, 1, 4, 10, 11, 19], "interior": [1, 4, 10], "empty": [],
                   "lower": [1, 4, 10, 11, 19], "upper": [0, 1, 4, 10]}
        for case, keys in initial.items():
            plan = model.program(case)
            moved, = [s for s in plan.steps if model.BUILD in s.rules]
            self.assertEqual(moved.command, "moveRange")
            self.assertEqual(moved.request["toShard"], "east")
            probes = [s for s in plan.steps if model.HINT in s.rules]
            self.assertEqual(len(probes), 6)
            self.assertTrue(all(type(p) is owners.DataStep for p in probes))
            inserted = sorted(keys + [8])
            updated = 4 if keys else 8
            for i, expected in enumerate((keys, inserted, [k for k in inserted if k != updated])):
                pair = probes[2*i:2*i+2]
                self.assertEqual([s.request["hint"] for s in pair], ["rank_asc", {"rank": 1}])
                for s in pair:
                    self.assertEqual([row["_id"] for row in rows(s)], expected)
                    self.assertTrue(all(row["rank"] >= 0 for row in rows(s)))
            unfiltered = [rows(s) for s in plan.steps if "interval.rows" in s.rules and type(s) is owners.DataStep]
            self.assertEqual([r["_id"] for r in unfiltered[-1]], inserted)
            self.assertEqual(next(r["rank"] for r in unfiltered[-1] if r["_id"] == updated), -1)

    def test_every_index_and_its_options_survive(self):
        plan = model.recovery()
        reopen, = [i for i, step in enumerate(plan.steps) if step.reopen_before]
        self.assertEqual(plan.steps[reopen].preserve, ("partitionId",))
        self.assertEqual(sum(model.BUILD in s.rules for s in plan.steps[:reopen]), 2)
        before, after = plan.steps[:reopen], plan.steps[reopen:]
        listings = [s for s in after if model.READY in s.rules]
        self.assertEqual(len(listings), 6)
        self.assertEqual(sum(model.READY in s.rules for s in before), 5)
        expected = rows(listings[1])
        indexes = [model.EXPIRY.specification(), model.RANK.specification(), {"name": "_id_", "key": {"_id": 1}}]
        check(expected, indexes, {})
        for changed in (indexes[1:], [*indexes, indexes[0]], [{**indexes[0], "expireAfterSeconds": 3600}, *indexes[1:]],
                        [indexes[0], {**indexes[1], "unique": True}, indexes[2]]):
            with self.assertRaises(Violation):
                check(expected, changed, {})
        identity = next(s for s in after if "partition.identity" in s.rules and type(s) is owners.DataStep)
        row = {"name": "items", "type": "collection", "info": {"uuid": Binary(bytes(16), 4)}}
        cursor = {"id": Long(0), "ns": identity.request["$db"] + ".$cmd.listCollections", "firstBatch": [row]}
        with self.assertRaises(Violation):
            check(identity.expect, {"ok": 1, "cursor": cursor}, {"partitionId": Binary(bytes(range(16)), 4)})

    def test_only_registered_sequences_use_the_second_shard(self):
        plans = [*model.histories(), model.recovery()]
        setup = owners.bootstrap()
        self.assertEqual(list(contract.compile_plans(model.SUITE)), [setup, *plans])
        self.assertEqual(list(run.deployments([setup, *plans])), [(replica.SHARDS, [setup, p]) for p in plans])
        for plan in plans:
            bad = replace(plan, steps=tuple(s for s in plan.steps if model.READY not in s.rules))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())
        with self.assertRaises(Unsupported):
            model.program("unregistered")
