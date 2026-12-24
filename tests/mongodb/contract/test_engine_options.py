from unittest import TestCase

from mongo80 import engine_options as engine
from mongo80.terms import Violation, check
import sources


class EngineTests(TestCase):
    @classmethod
    def setUpClass(cls):
        cls.vector, = sources.rows("storage_options")

    def test_native_guard_and_original_c_requests(self):
        c, i = engine.clients(self.vector)
        opts = {"storageEngine": {"wiredTiger": {"configString": "block_compressor=zlib"}}}
        self.assertEqual(c.steps[0].request["opts"], {**opts, "size": 1234, "max": 4567, "capped": True})
        self.assertEqual(i.steps[1].request["models"], [{"keys": {"hello": 1}, "options": opts}])
        with self.assertRaises(ValueError):
            list(engine.clients({**self.vector, "indexPrerequisite": None}))
        row = {"key": {"hello": 1}, "name": "hello_1"}
        primary = {"key": {"_id": 1}, "name": "_id_"}
        pattern = i.steps[-1].expect.fields["rows"]
        check(pattern, [primary, {**row, **opts}], {})
        with self.assertRaises(Violation):
            check(pattern, [primary, row], {})

    def test_strict_rejection_does_not_change_the_catalog(self):
        _, direct, defaults, *bad = engine.histories(self.vector)
        for plan in (direct, defaults):
            strict, missing, ordinary, exists = plan.steps
            check(strict.expect, {"ok": 0, "errmsg": "strict", "code": 323, "codeName": "APIStrictError"}, {})
            with self.assertRaises(Violation):
                check(strict.expect, {"ok": 1}, {})
            self.assertEqual(missing.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(len(exists.expect.fields["cursor"].fields["firstBatch"]), 1)
            self.assertNotIn("apiStrict", ordinary.request)
        for plan in bad:
            invalid, = [s for s in plan.steps if "engine.invalid" in s.rules]
            with self.assertRaises(Violation):
                check(invalid.expect, {"ok": 1}, {})
            if plan.name in ("engine_bad_default", "engine_bad_nested"):
                wrong, absent, control, created = plan.steps
                self.assertEqual(absent.expect.fields["cursor"].fields["firstBatch"], [])
                opts = self.vector["indexOptions"]
                self.assertEqual(control.request, {**wrong.request, "indexOptionDefaults": opts})
                entry, = created.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(entry.fields["options"].fields, {"indexOptionDefaults": opts})

    def test_recovery_preserves_both_levels(self):
        cases = engine.lifecycle(self.vector, True).steps
        self.assertTrue(cases[-3].reopen_before)
        batch = cases[-2].expect.fields["cursor"].fields["firstBatch"]
        opts = self.vector["indexOptions"]
        d = {"name": "users", "type": "collection"}
        check(batch, [{**d, "options": {**opts, "indexOptionDefaults": opts}}], {})
        for missing in (opts, {"indexOptionDefaults": opts}):
            with self.assertRaises(Violation):
                check(batch, [{**d, "options": missing}], {})
