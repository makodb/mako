import unittest

from mongo80 import shard_fields as sf
from mongo80.terms import Violation, check


class ShardFields(unittest.TestCase):
    def test_unknown_and_other_uuid_have_different_diagnostics(self):
        for command in ("shardCollection", sf.REFINE, "reshardCollection"):
            for source, actual in (("other", "other"), ("unused", None)):
                plan = sf.identity(command, source)
                bad, = [s for s in plan.steps if "keys.mismatch" in s.rules]
                supplied = sf.sessions.UNUSED
                db, coll = bad.request[command].split(".")
                error = {"ok": 0, "code": 361, "errmsg": "wrong id", "collectionUUID": supplied,
                         "db": db, "expectedCollection": coll, "actualCollection": actual}
                check(bad.expect, error, {"neighbor": supplied})
                for wrong in ({"actualCollection": coll}, {"expectedCollection": "other"}, {"code": 26}):
                    with self.assertRaises(Violation):
                        check(bad.expect, {**error, **wrong}, {"neighbor": supplied})

    def test_uniqueness_validation_is_independent_of_the_routing_flag(self):
        for mode in True, False:
            plan = sf.uniqueness(mode)
            flags = [s.request["enforceUniquenessCheck"] for s in plan.steps
                     if s.command in ("shardCollection", sf.REFINE)]
            self.assertEqual(flags, [mode] * (3 if mode else 2))
            catalog = [s.expect.fields["cursor"].fields["firstBatch"][0].fields["unique"]
                       for s in plan.steps if "keys.persist" in s.rules]
            self.assertEqual(catalog, [True] * len(flags))
            calls = [s.command for s in plan.steps if s.command in (sf.REFINE, "dropIndexes")]
            self.assertEqual(calls, [sf.REFINE, "dropIndexes", sf.REFINE] if mode else [sf.REFINE])

    def test_removed_chunk_option_cannot_silently_override_placement(self):
        for count in None, 0, 4:
            plan = sf.initial_chunks(count)
            command, lookup = [s for s in plan.steps if "keys.removed" in s.rules]
            self.assertEqual(command.request.get("numInitialChunks"), count)
            self.assertEqual(lookup.request["filter"], {"uuid": sf.CURRENT})
            self.assertEqual(lookup.expect.fields["cursor"].fields["firstBatch"], [{"shard": "config"}])

    def test_bucket_limits_are_changed_separately_before_creation(self):
        plan = sf.series_case("custom", sf.measurements.CUSTOM)
        *rejected, control = [s for s in plan.steps if s.command == "shardCollection"]
        fields = control.request["timeseries"]
        self.assertEqual([s.request for s in rejected], [
            {**control.request, "timeseries": {**fields, k: v}}
            for k in sf.measurements.CUSTOM for v in (0, 31536001)])
        for read in plan.steps[1:8:2]:
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [])

    def test_invalid_bucket_never_leaves_a_measurement_namespace(self):
        plan = sf.series_case("test", {"bucketRoundingSeconds": 1})
        rejected, verify = plan.steps
        with self.assertRaises(Violation):
            check(rejected.expect, {"ok": 1}, {})
        self.assertEqual(verify.expect.fields["cursor"].fields["firstBatch"], [])
