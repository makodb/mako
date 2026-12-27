from dataclasses import replace
from collections import Counter
import unittest

import contract
from mongo80 import placement_cases as cases, replica
from mongo80.placement import HASH, Placement, RANGE, balancer
from mongo80.terms import Long, Unsupported, Violation, check
import run


class PlacementTests(unittest.TestCase):
    def test_automatic_unique_index_enforces_writes(self):
        plan = next(h for h in cases.admission() if h.name == "place_unique")
        _, shard, listing, _, duplicate, final = plan.steps
        self.assertIn("placement.automatic", shard.rules)
        self.assertEqual(duplicate.expect.fields["writeErrors"][0].fields["code"].value, 11000)
        self.assertEqual([d["_id"] for d in final.expect.fields["cursor"].fields["firstBatch"]], [1, 2])
        batch = listing.expect.fields["cursor"].fields["firstBatch"]
        primary = {"name": "_id_", "key": {"_id": 1}}
        other = {"name": "arbitrary", "key": {"code": 1}, "unique": True}
        check(batch, [other, primary], {})
        for wrong in ({"unique": False}, {"key": HASH}, {"name": ""}):
            with self.assertRaises(Violation):
                check(batch, [primary, {**other, **wrong}], {})

    def test_populated_collection_requires_index_before_transition(self):
        p = Placement("test")
        p.insert((1, 1))
        p.shard()
        self.assertIn("placement.required", p.m.steps[-1].rules)
        self.assertIsNone(p.key)
        self.assertEqual(list(p.m.state.catalog.indexes), ["_id_"])
        with self.assertRaises(Unsupported):
            p.distribution()
        p.index()
        p.shard(unique=True)
        self.assertIsNone(p.key)
        p.shard()
        self.assertEqual(p.key, RANGE)
        self.assertIn("placement.existing", p.m.steps[-1].rules)
        with self.assertRaises(Unsupported):
            p.shard()

    def test_incompatible_options_do_not_establish_a_shard_key(self):
        for key, opts, reason in ((HASH, {"unique": True}, "hashed_unique"),
                                  (HASH, {"presplit": True}, "no_zones"),
                                  (RANGE, {"presplit": True}, "no_zones")):
            p = Placement("reject")
            p.shard(key, **opts)
            self.assertIn("placement." + reason, p.m.steps[-1].rules)
            if key == HASH and reason == "no_zones":
                check(p.m.steps[-1].expect, {"ok": 0, "code": 31387, "errmsg": "zones"}, {})
                with self.assertRaises(Violation):
                    check(p.m.steps[-1].expect, {"ok": 0, "code": 1, "errmsg": "other"}, {})
            self.assertIsNone(p.key)
            self.assertEqual(list(p.m.state.catalog.indexes), ["_id_"])
        p = Placement("fr", collated=True)
        p.shard()
        self.assertIn("placement.collation", p.m.steps[-1].rules)
        p.shard(simple=True)
        self.assertEqual(p.key, RANGE)

    def test_presplit_prerequisite_is_the_only_uncertain_index(self):
        case = next(h for h in cases.admission() if h.name == "place_no_zones")
        a, b = (s for s in case.steps if s.command == "listIndexes")
        primary = {"name": "_id_", "key": {"_id": 1}}
        hashed = {"name": "auto", "key": HASH}
        ranged = {"name": "other", "key": RANGE}

        def reply(*indexes):
            return {"ok": 1, "cursor": {"ns": a.request["$db"] + ".items",
                                        "id": Long(0), "firstBatch": [primary, *indexes]}}

        check(a.review.expect, reply(), {})
        with self.assertRaises(Violation):
            check(a.review.expect, reply(hashed), {})
        for wrong in (ranged, {**hashed, "unique": True}):
            with self.assertRaises(Violation):
                check(a.expect, reply(wrong), {})
        for early, later in (([], [ranged]), ([hashed], [hashed, ranged])):
            env = {}
            check(a.expect, reply(*early), env)
            check(b.expect, reply(*later), env)
            with self.assertRaises(Violation):
                check(b.expect, reply(*([ranged] if early else [ranged, hashed])), env)
        middle = case.steps[3]
        for gap in ((middle, middle), (replace(a, expect=a.expect.choices[0]),)):
            with self.assertRaisesRegex(ValueError, "intervening"):
                contract.validate([replace(case, steps=(a, *gap, b))], contract.rulebook())

    def test_empty_sharded_collection_owns_no_bytes(self):
        p = Placement("empty")
        p.shard()
        p.distribution()
        row = p.m.steps[-1].expect.fields["cursor"].fields["firstBatch"][0].fields["shards"][0]
        zero = {"shardName": "config", "numOwnedDocuments": 0, "numOrphanedDocs": 0,
                "ownedSizeBytes": Long(0), "orphanedSizeBytes": Long(0)}
        check(row, zero, {})
        with self.assertRaises(Violation):
            check(row, {**zero, "ownedSizeBytes": 1}, {})

    def test_distribution_requires_exact_ownership_after_delete(self):
        first = next(cases.admission())
        reports = [s.expect.fields["cursor"].fields["firstBatch"][0].fields["shards"] for s in first.steps
                   if "placement.distribution" in s.rules]
        shard = {"shardName": "config", "numOwnedDocuments": Long(3), "numOrphanedDocs": 0,
                 "ownedSizeBytes": Long(93), "orphanedSizeBytes": 0}
        check(reports[0], [shard], {})
        check(reports[1], [{**shard, "numOwnedDocuments": 1, "ownedSizeBytes": 31}], {})
        for bad in ({"numOwnedDocuments": 2}, {"numOrphanedDocs": 1}, {"shardName": "foreign"},
                    {"ownedSizeBytes": 92}, {"ownedSizeBytes": 93.0}, {"orphanedSizeBytes": 1}):
            with self.assertRaises(Violation):
                check(reports[0], [{**shard, **bad}], {})

    def test_round_admission_requires_both_switches(self):
        p = Placement("switches")
        self.assertFalse(p.eligible())
        with self.assertRaises(Unsupported):
            p.migrations(False)
        p.shard()
        self.assertTrue(p.eligible())
        p.migrations(False)
        self.assertFalse(p.eligible())
        p.configure(enableBalancing=False, enableAutoMerger=False)
        p.migrations(True)
        self.assertFalse(p.eligible())
        p.configure(enableBalancing=True)
        self.assertTrue(p.eligible())
        self.assertFalse(p.auto_merge)
        with self.assertRaises(Unsupported):
            p.migrations(1)
        self.assertTrue(p.eligible())

    def test_chunk_size_preservation_and_reset(self):
        p = cases.controls("test")
        steps = [s for s in p.m.steps if s.command == "balancerCollectionStatus"]
        checks = [s.expect for s in steps]
        self.assertEqual([c.fields["chunkSize"].value for c in checks], [128, 256, 256, 512, 128])
        reply = {"ok": 1, "chunkSize": 128.0, "balancerCompliant": True}
        check(checks[-1], reply, {})
        check(steps[-1].review.expect, {**reply, "chunkSize": Long(128)}, {})
        with self.assertRaises(Violation):
            check(steps[-1].review.expect, reply, {})
        for value in (128.01, 127, "128", True):
            with self.assertRaises(Violation):
                check(checks[-1], {**reply, "chunkSize": value}, {})
        with self.assertRaises(Violation):
            check(checks[-1], {"ok": 1, "chunkSize": 128, "balancerCompliant": True,
                               "firstComplianceViolation": "chunksImbalance"}, {})
        with self.assertRaises(Unsupported):
            p.configure(enableBalancing=1)
        self.assertEqual(p.size, 128)

    def test_c_size_reply_and_manual_integer_requirement_are_independent(self):
        plan = next(cases.clients())
        index, step = next((i, s) for i, s in enumerate(plan.steps, 1) if s.command == "balancerCollectionStatus")
        reply = {"ok": 1, "chunkSize": 128.0, "balancerCompliant": True}
        result = {"reply": reply, "success": True, "events": [{"name": step.command, "database": "admin",
                  "command": step.request["command"]}]}
        report, passed = run.empty_counts(), Counter()
        run.check_public_result(plan, index, step, result, {}, report, passed)
        self.assertEqual(passed["client.range_size"], 1)
        self.assertEqual(passed["client.chunk_size"], 0)
        self.assertEqual(report["sourceReviews"], [{"history": plan.name, "step": index,
                                                   "rule": "client.chunk_size", "matched": False}])
        reply["chunkSize"] = Long(128)
        run.check_public_result(plan, index, step, result, {}, report, passed)
        self.assertTrue(report["sourceReviews"][-1]["matched"])
        reply["chunkSize"] = 127.99
        with self.assertRaises(Violation):
            run.check_public_result(plan, index, step, result, {}, report, passed)
        self.assertEqual(len(report["sourceReviews"]), 2)

    def test_round_counter_monotonicity_does_not_fix_round_timing(self):
        off, on = balancer().steps[1:4:2]
        env = {}
        status = {"ok": 1, "mode": "off", "inBalancerRound": True, "numBalancerRounds": Long(9)}
        check(off.expect, status, env)
        with self.assertRaises(Violation):
            check(on.expect, {**status, "mode": "full", "numBalancerRounds": 8}, env)
        check(on.expect, {**status, "mode": "full", "inBalancerRound": False}, env)

    def test_private_balancer_and_cluster_wide_consistency_runs(self):
        plans = run.selected("placement", None)
        groups = list(run.deployments(plans))
        self.assertEqual(sum(len(group) - 1 for _, group in groups), len(plans) - 1)
        for profile, group in groups:
            self.assertEqual(profile, replica.ROUTER)
            self.assertEqual(group[0].name, replica.ROUTER_INIT)
            if any(s.command in ("balancerStart", "balancerStop") or
                   s.command == "checkMetadataConsistency" and s.request.get("$db") == "admin"
                   for h in group for s in h.steps):
                self.assertEqual(len(group), 2)
        self.assertCountEqual([h.name for h in plans[1:]], [h.name for h in [*cases.histories(), *cases.clients()]])

    def test_client_commands_keep_database_and_exact_fields(self):
        calls = {s.command: s for h in contract.compile_plans("placement") if "api" in h.steps[0].request
                 for s in h.steps}
        shard = calls["shardCollection"]
        self.assertEqual(shard.request["database"], "admin")
        self.assertEqual(shard.request["command"]["key"], RANGE)
        self.assertEqual(calls["checkMetadataConsistency"].request["database"], "catalog_route_client_sizing")
        self.assertEqual(calls["setAllowMigrations"].request["command"]["allowMigrations"], True)
