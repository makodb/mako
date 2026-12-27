import unittest

from mongo80 import replica, series_routing as routed
from mongo80.terms import Long, Violation, check
import run


class SeriesRoutingTests(unittest.TestCase):
    def test_only_metadata_and_final_ranged_time(self):
        fields = routed.declaration()
        for key in ({"metadata": 1}, {"metadata.location": "hashed"}, {"metadata.site": 1, "timestamp": 1}):
            self.assertTrue(routed.eligible(fields, key))
        for key in ({}, {"metadata.": 1}, {"metadata": True}, {"_id": 1}, {"metadataX": 1},
                    {"timestamp": "hashed"}, {"timestamp": 1, "metadata": 1}, {"speed": 1}):
            self.assertFalse(routed.eligible(fields, key))

    def test_populated_series_requires_support_and_reuses_configuration(self):
        _, existing, absent, *others, batches = routed.histories()
        self.assertEqual(batches.steps[-1].command, "getMore")
        shard = existing.steps[3]
        self.assertNotIn("timeseries", shard.request)
        self.assertEqual(existing.steps[2].request["indexes"][0]["key"], shard.request["key"])
        self.assertEqual(absent.steps[2].request["key"], shard.request["key"])
        with self.assertRaises(Violation):
            check(absent.steps[2].expect, {"ok": 1}, {})
        for case in others:
            self.assertIn("route_series.reject", case.steps[1].rules)
            self.assertEqual(case.steps[-1].command, "find")

    def test_both_indexes_and_correct_public_path_are_required(self):
        plan = routed.fresh("witness")
        create, _, indexes = plan.steps[:3]
        self.assertEqual(create.request["timeseries"], routed.declaration())
        first = {"name": "compound", "key": {"metadata": 1, "timestamp": 1}}
        second = {"name": "support", "key": {"metadata.sensorId": 1}}
        ns = create.request["shardCollection"]
        result = {"id": Long(0), "ns": ns, "firstBatch": [second, first]}
        check(indexes.expect, {"ok": 1, "cursor": result}, {})
        for rows in ([first], [second], [first, {**second, "key": {"meta.sensorId": 1}}]):
            with self.assertRaises(Violation):
                check(indexes.expect, {"ok": 1, "cursor": {**result, "firstBatch": rows}}, {})

    def test_router_bootstrap_and_issued_c_command(self):
        profile, plans = list(run.deployments(run.selected("series-routing", None)))[0]
        self.assertEqual(profile, replica.ROUTER)
        self.assertEqual(plans[0].name, replica.ROUTER_INIT)
        self.assertEqual(len(plans), 11)
        call = plans[-2].steps[0]
        self.assertEqual(plans[-1].steps[-1].request["api"], "mongoc_collection_find_with_opts")
        self.assertEqual(call.request["database"], "admin")
        self.assertEqual(call.request["command"]["timeseries"], routed.declaration())
        started, = call.expect.fields["events"]
        with self.assertRaises(Violation):
            check(started["command"], {"shardCollection": "sensors.items", "key": {"metadata.sensorId": 1}}, {})
