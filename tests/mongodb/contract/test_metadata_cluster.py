from dataclasses import replace
import unittest

import contract
import run
import sources
from mongo80 import metadata_checks, metadata_cluster as model, metadata_indexes as cases, owners, replica, routing
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class DistributedMetadataTests(unittest.TestCase):
    uuid = Binary(bytes(range(16)), 4)
    a = model.Owner("west", uuid)
    b = model.Owner("east", uuid)
    catalog = model.Catalog("shop.books", "west", (a, b), sharded=uuid)
    stray = model.Catalog("shop.books", "west", (b,))

    def test_details_for_each_documented_case(self):
        rows = {r["type"]: r for r in sources.rows("inconsistencies")}
        seen = set()
        for state in [replace(self.catalog, primary=None), self.stray,
                      replace(self.catalog, owners=(self.a, replace(self.b, capped=True,
                              routing=False, indexes=(cases.PLAIN,))))]:
            for finding in model.findings(state, check_indexes=True):
                name = finding.fields["type"]
                details = finding.fields["details"].fields
                self.assertEqual(details["namespace"], state.namespace)
                self.assertEqual(set(details), set(rows[name]["fields"]))
                self.assertEqual(rows[name]["status"], "offline")
                seen.add(name)
        self.assertEqual(seen, model.MODELED)
        self.assertFalse(seen & metadata_checks.LOCAL)
        self.assertEqual(seen | metadata_checks.LOCAL, set(rows))

    def test_registered_move_distinguishes_misplaced_data(self):
        finding, = model.findings(self.stray)
        details = {"namespace": "shop.books", "shard": "east", "localUUID": self.uuid}
        self.assertEqual(finding.fields["details"].fields, details)
        self.assertEqual(model.findings(replace(self.stray, moved_to="east")), [])
        self.assertEqual(model.findings(replace(self.stray, primary="east")), [])
        with self.assertRaises(Unsupported):
            model.findings(replace(self.stray, moved_to="west"))

    def test_missing_database_and_missing_shard_cache_are_independent(self):
        hidden = replace(self.catalog, primary=None, owners=(self.a, replace(self.b, routing=False)))
        reports = {x.fields["type"]: x.fields["details"] for x in model.findings(hidden)}
        identity = {"_id": "shop.books", "key": {"_id": 1}, "uuid": self.uuid}
        subject = reports["HiddenShardedCollection"].fields["collection"]
        check(subject, {**identity, "unique": False}, {})
        with self.assertRaises(Violation):
            check(subject, {**identity, "uuid": Binary(bytes(16), 4)}, {})
        self.assertEqual(reports["ShardMissingCollectionRoutingInfo"].fields,
                         {"namespace": "shop.books", "collectionUUID": self.uuid, "shard": "east"})

    def test_options_group_members_and_config_by_value(self):
        self.assertFalse(model.findings(replace(self.catalog, config_capped=False)))
        state = replace(self.catalog, owners=(self.a, replace(self.b, capped=True)), config_capped=False)
        result, = model.findings(state)
        groups = result.fields["details"].fields["options"]
        a = {"shards": ["config", "west"], "options": {"capped": False}}
        b = {"shards": ["east"], "options": {"capped": True}}
        check(groups, [b, a], {})
        for bad in ([b], [a, b, b], [a, {**b, "shards": ["west"]}], [a, {**b, "options": {"capped": 1}}]):
            with self.assertRaises(Violation):
                check(groups, bad, {})

    def test_index_union_and_expiration_metadata(self):
        state = replace(self.catalog, owners=(replace(self.a, indexes=(cases.PLAIN, cases.SHORT)),
                                              replace(self.b, indexes=(cases.LONG,))))
        self.assertFalse(model.findings(state))
        findings = model.findings(state, check_indexes=True)
        by_name = {f.fields["details"].fields["info"].fields["indexName"]: f.fields["details"].fields["info"]
                   for f in findings}
        self.assertEqual(set(by_name), {"labels", "expiry"})
        missing = {"missingFromShards": ["east"], "indexName": "labels", "inconsistentProperties": []}
        check(by_name["labels"], missing, {})
        for names in ([], ["east", "east"], ["west"]):
            with self.assertRaises(Violation):
                check(by_name["labels"], {**missing, "missingFromShards": names}, {})
        values = [{"k": "expireAfterSeconds", "v": v} for v in (Long(3600), 600)]
        ttl = {"indexName": "expiry", "missingFromShards": [], "inconsistentProperties": values}
        check(by_name["expiry"], ttl, {})
        for bad in ([], values[:-1], values + values, [*values[:-1], {"k": "expireAfterSeconds", "v": 600.0}]):
            with self.assertRaises(Violation):
                check(by_name["expiry"], {**ttl, "inconsistentProperties": bad}, {})
        same = replace(state, owners=(replace(self.a, indexes=(cases.SHORT,)), replace(self.b, indexes=(cases.SHORT,))))
        self.assertFalse(model.findings(same, check_indexes=True))

    def test_unknown_combinations_are_not_clean_results(self):
        for parts in ((), (self.a, self.a), (self.a, replace(self.b, local=Binary(bytes(16), 4))),
                      (self.a, replace(self.b, indexes=(cases.PLAIN, cases.PLAIN))),
                      (replace(self.a, indexes=(cases.SHORT,)),
                       replace(self.b, indexes=(model.Index("expiry", "other", 600),)))):
            with self.assertRaises(Unsupported):
                model.findings(replace(self.catalog, owners=parts), check_indexes=True)

    def test_private_index_maintenance_scopes_and_repair(self):
        setup, histories = owners.bootstrap(), cases.histories()
        self.assertEqual(list(run.deployment_groups([setup, *histories])),
                         [(replica.SHARDS, [setup, p]) for p in histories])
        for p in histories:
            controls = [s for s in p.steps if s.command == "checkMetadataConsistency"]
            self.assertEqual([s.request.get("checkIndexes") for s in controls[:3]], [True, None, False])
            count = lambda s: len(s.expect.fields["cursor"].fields["firstBatch"].members)
            self.assertEqual(list(map(count, controls[:3])), [0, 0, 0])
            self.assertEqual(list(map(count, controls[3:6])), [2 if p.name.endswith("ttl") else 1] * 3)
            self.assertEqual(list(map(count, controls[-3:])), [0, 0, 0])
            edits = [s for s in p.steps if "diagnostic.seed" in s.rules]
            self.assertTrue(all(s.on_member != (type(s) is owners.DataStep) for s in edits))
            self.assertEqual(edits[0].on_member, routing.SHARD in p.name)
            self.assertFalse(any(s.request["$db"] == "config" for s in edits))
            altered = replace(p, steps=tuple(s for s in p.steps if s != edits[0]))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([altered], contract.rulebook())
