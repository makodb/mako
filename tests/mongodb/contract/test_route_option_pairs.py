"""Router state, option contrasts, payloads and prior identity checks."""

from dataclasses import replace
import unittest

import contract
import ledger
import option_evidence
import run
from mongo80 import route_option_pairs as cases, stable_client
from mongo80.terms import Binary, Long, Number, Ref


class RouterOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {p.name.removeprefix("route_type_"): p for p in cases.histories(driver=False)}
        plans = stable_client.ordinary(cases.histories(driver=True))
        cls.client = {p.name.removeprefix("driver-route_type_"): p for p in plans}

    def test_exact_paths_and_only_registered_rejections_can_continue(self):
        plans = list(self.raw.values())
        _, manual = ledger.options(plans)
        evidence = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, plans)
        self.assertEqual(evidence["totals"]["typePair"]["planned"], 26)
        self.assertEqual(evidence["totals"]["valuePair"]["planned"], 2)
        self.assertEqual({(r["command"], r["path"]) for r in evidence["options"] if "typePair" in r},
                         {(k, p) for k, paths in cases.SCOPE.items() for p in paths})
        for key, plan in self.raw.items():
            client = self.client[key]
            for i, (step, call) in enumerate(zip(plan.steps, client.steps, strict=True), 1):
                self.assertEqual(step.command, call.command)
                if step.invalid_type:
                    self.assertFalse(call.expect.fields["success"])
                    self.assertTrue(run.independent_tail(plan, i))
                    self.assertTrue(run.independent_tail(client, i))
                elif step.command == "listCollections":
                    self.assertFalse(run.independent_tail(plan, i))
        plan = self.raw["ordinary"]
        self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 6))

    def test_router_setup_precedes_all_controls(self):
        names = {p.name for p in (*self.raw.values(), *self.client.values())}
        for selected in (contract.compile_plans("all"), run.selected(cases.SUITE, None)):
            paired = set()
            for _, group in run.deployments(selected):
                overlap = names.intersection(p.name for p in group)
                if overlap:
                    self.assertEqual(group[0].name, cases.placement.replica.SETUPS[group[0].profile])
                    paired.update(overlap)
            self.assertEqual(paired, names)

    def test_catalog_stays_unsharded_until_the_control(self):
        plan = self.raw["ordinary"]
        checks = [s.expect.fields["cursor"].fields["firstBatch"][0].fields for s in plan.steps
                  if "cluster_catalog.shards" in s.rules or "cluster_catalog.default" in s.rules]
        self.assertEqual([c["sharded"] for c in checks], [False] * 4 + [True])
        self.assertEqual(len({c["info"].fields["uuid"] for c in checks}), 1)
        self.assertEqual(checks[-1]["shardKey"], {"code": 1})

    def test_time_series_creation_cannot_leak_across_bad_requests(self):
        plan = self.raw["measurements"]
        listings = [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps
                    if s.command == "listCollections"]
        self.assertEqual(listings[:-1], [[]] * 6)
        self.assertEqual(len(listings[-1]), 1)
        declarations = [s.request["timeseries"] for s in plan.steps if s.command == "shardCollection"]
        self.assertEqual(declarations[0], Binary(b"wrong"))
        self.assertEqual([m["granularity"] for m in declarations[-2:]], ["weeks", "hours"])

    def test_same_key_uses_one_source_identity(self):
        plan = self.raw["unchanged"]
        requests = [s.request for s in plan.steps if s.command == "reshardCollection"]
        self.assertEqual(len(requests), 8)
        self.assertIs(requests[-1]["forceRedistribution"], False)
        self.assertNotIn("reshardingUUID", requests[-1])
        snapshots = [s.expect.fields["cursor"].fields["firstBatch"][0].fields for s in plan.steps
                     if "keys.persist" in s.rules]
        self.assertEqual([s["uuid"] for s in snapshots], [cases.identity.CURRENT] * 8)
        self.assertIs(type(snapshots[-1]["uuid"]), Ref)

    def test_metadata_deadline_width_and_cursor_nesting(self):
        requests = [s for s in self.raw["metadata"].steps if s.command == "checkMetadataConsistency"]
        self.assertEqual([s.request["dbMetadataLockMaxTimeMS"] for s in requests[-4:]],
                         [-1, Long(2**31), 10000, 2**31 - 1])
        self.assertIs(type(requests[-3].request["dbMetadataLockMaxTimeMS"]), Long)
        self.assertEqual(requests[1].request["cursor"], Binary(b"wrong"))
        self.assertEqual(requests[2].request["cursor"], {"batchSize": Binary(b"wrong")})

    def test_collection_settings_and_cluster_mode(self):
        plan = self.raw["configure"]
        states = [s.expect.fields["cursor"].fields["firstBatch"][0].fields for s in plan.steps if s.review]
        flags = [(v["chunkSize"], v["autoMergingEnabled"], v["balancingEnabled"]) for v in states]
        self.assertEqual(flags, [(Number(128), True, True)] * 5 + [(Number(256), False, False),
                                                                   (Number(512), True, True)])
        public = [s.review.rule for s in self.client["configure"].steps if getattr(s, "review", None)]
        self.assertEqual(public, ["client.route_integer"] * len(states))
        mode = [s.expect.fields["mode"] for s in self.raw["balance"].steps if s.command == "balancerStatus"]
        self.assertEqual(mode, ["off", "full", "full", "off", "off", "full"])
