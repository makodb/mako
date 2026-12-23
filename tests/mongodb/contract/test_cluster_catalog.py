import unittest

import contract
from mongo80 import cluster_catalog as catalog
from mongo80.placement import Placement
from mongo80.terms import Binary, Long, Violation, check


def member(step):
    return step.expect.fields["cursor"].fields["firstBatch"][0]


class ClusterCatalogTests(unittest.TestCase):
    def test_known_identity_and_default_omissions(self):
        p = Placement("catalog_check")
        ref = catalog.identity(p.m)
        uid = Binary(bytes(range(16)), 4)
        env = {ref.name: uid}
        pattern = member(catalog.describe(p.m, p=p))
        row = {"ns": p.ns, "db": p.db, "type": "collection", "idIndex": {"key": {"_id": 1}, "name": "_id_"},
               "info": {"readOnly": False, "uuid": uid}, "options": {}, "sharded": False, "extra": 1}
        check(pattern, row, env)
        for wrong in ({"info": {"readOnly": False, "uuid": Binary(bytes(16), 4)}},
                      {"sharded": True}, {"shardKey": {"x": 1}}, {"shards": []}, {"chunkSize": 128}):
            with self.assertRaises(Violation):
                check(pattern, {**row, **wrong}, env)
        p.shard()
        placed = member(catalog.describe(p.m, p=p, shards=True))
        check(placed, {**row, "sharded": True, "shardKey": p.key, "shards": [catalog.SHARD]}, env)
        with self.assertRaises(Violation):
            check(placed, row, env)

    def test_only_explicit_balancing_metadata_changes(self):
        history = catalog.balancing()
        sized = [s for s in history.steps if "cluster_catalog.configured" in s.rules]
        settings = [member(s) for s in sized]
        self.assertEqual([s.fields["balancingEnabled"] for s in settings], [False, True])
        self.assertEqual([s.fields["autoMergingEnabled"] for s in settings], [False, True])
        for step, spec, size in zip(sized, settings, (256, 512), strict=True):
            check(spec.fields["chunkSize"], Long(size), {})
            check(spec.fields["chunkSize"], float(size), {})
            encoded = {"cursor": {"firstBatch": [{"chunkSize": size}]}}
            check(step.review.expect, encoded, {})
            encoded["cursor"]["firstBatch"][0]["chunkSize"] = float(size)
            with self.assertRaises(Violation):
                check(step.review.expect, encoded, {})
            for invalid in (128, size + 0.1, -1):
                with self.assertRaises(Violation):
                    check(spec.fields["chunkSize"], invalid, {})
        for s in history.steps:
            if "cluster_catalog.sharded" in s.rules:
                self.assertTrue(set(catalog.BALANCE) <= set(member(s).absent))

    def test_view_options_and_read_only_status(self):
        stages = [s for s in catalog.view().steps if "cluster_catalog.view" in s.rules]
        for stage, expected in zip(stages, (1, 2), strict=True):
            pattern = member(stage)
            self.assertTrue(pattern.fields["info"].fields["readOnly"])
            self.assertIn("uuid", pattern.fields["info"].absent)
            self.assertIn("idIndex", pattern.absent)
            self.assertEqual(pattern.fields["options"].fields["pipeline"], [{"$match": {"x": expected}}])

    def test_scope_after_drop_and_recreate(self):
        history = catalog.ordinary()
        identities = [member(s).fields["info"].fields["uuid"] for s in history.steps if s.command == "listCollections"]
        self.assertEqual(len(identities), 2)
        self.assertNotEqual(identities[0].name, identities[1].name)
        self.assertTrue(all(uid.fresh for uid in identities))
        empty = [s for s in history.steps if "cluster_catalog.scope" in s.rules]
        self.assertEqual(len(empty), 2)
        for stage in empty:
            self.assertEqual(stage.expect.fields["cursor"].fields["firstBatch"], [])
        self.assertIn(history, contract.compile_plans("replica"))
        self.assertEqual({h.profile for h in contract.compile_plans("cluster-catalog")}, {"replica", "router"})
