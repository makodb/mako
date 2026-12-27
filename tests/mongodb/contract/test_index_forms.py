from dataclasses import replace
import unittest

import contract
from mongo80 import index_forms as forms, metadata, routing
from mongo80.terms import Violation, check


class IndexForms(unittest.TestCase):
    def test_time_series_mapping_requires_the_original_key_and_order(self):
        for direction in (-1, 1):
            h = forms.time_series(direction)
            name = "system.buckets." + h.name
            plain, detailed = [s.expect.fields["cursor"].fields["firstBatch"].members[0]
                               for s in h.steps if s.request.get("listIndexes") == name
                               and s.expect.fields["cursor"].fields["firstBatch"].members]
            self.assertEqual(detailed.fields["spec"], plain)
            self.assertEqual(plain.fields["originalSpec"].fields["key"], {"x": direction})
            key = {"control.min.x": 1, "control.max.x": 1} if direction == 1 else {
                "control.max.x": -1, "control.min.x": -1}
            original = {"name": "by_metric", "key": {"x": direction}, "v": 2}
            row = {**original, "key": key, "originalSpec": original}
            check(plain, row, {})
            for extra in ({"key": dict(reversed(list(key.items())))},
                          {"originalSpec": {**original, "key": key}}, {"bucketSize": 1}):
                with self.assertRaises(Violation):
                    check(plain, {**row, **extra}, {})

    def test_retired_option_is_not_preserved(self):
        case = forms.legacy()
        self.assertEqual(case.steps[1].request, case.steps[6].request)
        self.assertTrue(case.steps[1].request["indexes"][0]["dropDups"])
        stored = case.steps[7].expect.fields["cursor"].fields["firstBatch"].members[-1]
        with self.assertRaises(Violation):
            check(stored, {**stored.fields, "dropDups": False}, {})

    def test_enabled_and_default_profiles_are_distinct(self):
        off, on = (forms.columns(flag) for flag in (False, True))
        for h in (off, on):
            switched = forms.PROFILE if h is off else "standalone"
            with self.assertRaisesRegex(ValueError, "columnstore fixture"):
                contract.validate([replace(h, profile=switched)], contract.rulebook())
        listed = on.steps[-5].expect.fields["cursor"].fields["firstBatch"].members[-1]
        with self.assertRaises(Violation):
            check(listed, {**listed.fields, "columnstoreCompressor": "none"}, {})

    def test_router_errors_need_the_specific_shard(self):
        validation = [s for s in metadata.routed().steps if s.command == "validateDBMetadata"]
        findings = [s.expect.fields["apiVersionErrors"].members for s in validation]
        self.assertEqual([len(f) for f in findings], [0, 1, 0, 0])
        error, = findings[1]
        full = {"ns": "catalog_meta_router.items", "codeName": "APIStrictError", "code": 323, "errmsg": "strict"}
        check(error, {**full, "shard": routing.SHARD}, {})
        with self.assertRaises(Violation):
            check(error, full, {})
