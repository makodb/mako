from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, partition_distribution as model, replica
from mongo80.terms import Kind, Long, Millis, Ref, Unsupported, Violation, WithinDelay, check


def metrics(step):
    literal = step.review.expect if step.review else step.expect
    row, = literal.fields["cursor"].fields["firstBatch"]
    return {r.fields["shardName"]: {key: v.value for key, v in r.fields.items() if key != "shardName"}
            for r in row.fields["shards"].members}


def records(plan):
    return [metrics(s) for s in plan.steps if model.TOTALS in s.rules]


class PhysicalDistributionTests(unittest.TestCase):
    def test_distribution_must_use_the_checked_average_for_its_own_member(self):
        plan = model.program("sole")
        i = next(i for i, step in enumerate(plan.steps) if model.TOTALS in step.rules)
        snapshot, result = plan.steps[i-1:i+1]
        self.assertTrue(snapshot.on_member)
        self.assertIn(model.PHYSICAL, snapshot.rules)
        physical, = snapshot.expect.fields["cursor"].fields["firstBatch"]
        ns = physical.fields["ns"]
        total = metrics(result)["config"]["ownedSizeBytes"]
        count = metrics(result)["config"]["numOwnedDocuments"]
        self.assertGreater(total % count, 0)
        avg = total // count
        storage = {"size": total, "count": count, "avgObjSize": avg, "numOrphanDocs": 0}
        def stats_reply(**change):
            data = {"ns": ns, "storageStats": {**storage, **change}}
            return {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": [data]}}
        def report(size):
            item = {"shardName": "config", **metrics(result)["config"], "ownedSizeBytes": size}
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate",
                                        "firstBatch": [{"ns": ns, "shards": [item]}]}}
        for wrong in ({"count": count + 1}, {"size": total - 1}, {"numOrphanDocs": 1},
                      {"avgObjSize": avg - 1}, {"avgObjSize": True}, {"avgObjSize": avg + 0.1}):
            with self.assertRaises(Violation):
                check(snapshot.expect, stats_reply(**wrong), {})
        for mean in (avg, avg + 1, total / count):
            env = {}
            check(snapshot.expect, stats_reply(avgObjSize=mean), env)
            predicted = int(count * mean)
            check(result.expect, report(predicted), env)
            with self.assertRaises(Violation):
                check(result.expect, report(predicted + 1), env)
            if predicted != total:
                with self.assertRaises(Violation):
                    check(result.expect, report(total), env)
                with self.assertRaises(Violation):
                    check(result.review.expect, report(predicted), {})
        check(result.review.expect, report(total), {})

    def test_equal_width_control_includes_all_five_metrics(self):
        size = model.octets(model.new_row(1, True))
        for plan in model.histories():
            if not plan.name.endswith("_fixed"):
                continue
            self.assertGreater(len(records(plan)), 2)
            for observation in records(plan):
                for data in observation.values():
                    self.assertEqual(data["ownedSizeBytes"], size * data["numOwnedDocuments"])
                    self.assertEqual(data["orphanedSizeBytes"], size * data["numOrphanedDocs"])
        with self.assertRaises(Unsupported):
            model.waiting(uniform=1)

    def test_each_change_affects_only_the_current_owner(self):
        before, east, west, extra_west, extra_east, last = records(model.program("shared"))
        self.assertEqual(before["east"]["numOwnedDocuments"], 6)
        self.assertEqual(before["config"]["numOwnedDocuments"], 5)
        self.assertEqual(before["config"], east["config"])
        self.assertEqual(east["east"], west["east"])
        delta = len("new label 4 雪".encode()) - len("item4")
        for a, b, owner in ((before, east, "east"), (east, west, "config")):
            self.assertEqual(b[owner]["ownedSizeBytes"] - a[owner]["ownedSizeBytes"], delta)
        self.assertEqual(extra_west["config"]["numOwnedDocuments"], 6)
        self.assertEqual(extra_east["east"]["numOwnedDocuments"], 7)
        self.assertEqual(extra_east["config"], last["config"])
        self.assertEqual(last["east"]["numOwnedDocuments"], 6)

    def test_primary_without_chunks_or_orphans_is_absent(self):
        first, *after = records(model.program("sole"))
        self.assertEqual(set(first), {"config"})
        self.assertTrue(all(set(r) == {"east"} for r in after))
        self.assertEqual(first["config"], after[0]["east"])
        self.assertEqual(after[-2], after[-1])

    def test_retained_bytes_belong_only_to_the_original_copy(self):
        plan = model.waiting()
        first, moved, written = records(plan)
        self.assertEqual(moved["config"], written["config"])
        self.assertEqual(moved["config"]["ownedSizeBytes"], 0)
        self.assertEqual(moved["config"]["numOrphanedDocs"], 4)
        self.assertEqual(moved["config"]["orphanedSizeBytes"], first["config"]["ownedSizeBytes"])
        self.assertEqual(first["config"], moved["east"])
        self.assertEqual(written["east"]["numOwnedDocuments"], 5)
        one, _ = [s for s in plan.steps if model.ORPHANS in s.rules]
        one = replace(one, expect=one.review.expect)
        donor, recipient = [{"shardName": k, **moved[k]} for k in ("config", "east")]
        row, = one.expect.fields["cursor"].fields["firstBatch"]

        def reply(*shards):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "admin.$cmd.aggregate",
                                        "firstBatch": [{"ns": row.fields["ns"], "shards": list(shards)}]}}

        check(one.expect, reply(recipient, donor), {})
        with self.assertRaisesRegex(Violation, "shard 'east' failed .*ownedSizeBytes"):
            check(one.expect, reply({**recipient, "ownedSizeBytes": 0}, donor), {})
        with self.assertRaisesRegex(Violation, "missing member"):
            check(one.expect, reply(recipient, {**donor, "numOrphanedDocs": 0},
                                    {**donor, "orphanedSizeBytes": 0}), {})
        for invalid in (reply(recipient), reply(donor, donor),
                        reply({**donor, "numOrphanedDocs": 0}, recipient),
                        reply(donor, {**recipient, "ownedSizeBytes": 0}),
                        reply({**donor, "numOwnedDocuments": 0.0}, recipient)):
            with self.assertRaises(Violation):
                check(one.expect, invalid, {})

    def test_snapshot_cannot_claim_retention_after_the_delay(self):
        plan = model.waiting()
        start, end = [s for s in plan.steps if model.CLOCK in s.rules]
        self.assertTrue(start.on_member and end.on_member)
        env = {}
        check(start.expect, {"ok": 1, "localTime": Millis(1000)}, env)
        for t in (1000, 900999):
            check(end.expect, {"ok": 1, "localTime": Millis(t)}, env)
        for t in (999, 901000):
            with self.assertRaises(Violation):
                check(end.expect, {"ok": 1, "localTime": Millis(t)}, env)
        with self.assertRaises(Unsupported):
            WithinDelay(Ref("start", Kind.LOGICAL_TIME), 1000)
        with self.assertRaises(Unsupported):
            model.program("unsupported")

    def test_migration_observations_require_the_locked_private_pair(self):
        setup = owners.bootstrap()
        plans = model.histories()
        self.assertEqual(list(run.deployments([setup, *plans])),
                         [(replica.SHARDS, [setup, p]) for p in plans])
        for plan in plans:
            changed = replace(plan, steps=tuple(s for s in plan.steps if model.TOTALS not in s.rules))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([changed], contract.rulebook())
