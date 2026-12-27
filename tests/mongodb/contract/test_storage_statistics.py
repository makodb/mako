import unittest

from mongo80 import range_size, storage_statistics as stats
from mongo80.terms import Long, Violation, check


class StorageStatistics(unittest.TestCase):
    def test_strict_statistics_change_only_validation_level(self):
        plan = next(p for p in stats.histories() if p.name == "statistics_details_strict")
        bad, good = [s for s in plan.steps if "validationLevel" in s.request]
        self.assertIs(bad.expect, stats.REJECT)
        self.assertEqual(bad.request, {**good.request, "validationLevel": "invalid"})
        self.assertEqual(good.request["validationLevel"], "strict")
        self.assertIn("wiredTiger", good.expect.fields)

    def test_limits_include_the_crossing_record_and_require_named_counts(self):
        limits = {"records": (192, 2), "bytes": (64, 1), "equal": (192, 2), "unlimited": (384, 3),
                  "both": (64, 1)}
        for plan in range_size.limits()[:-1]:
            first, admin, unrestricted = plan.steps[1:4]
            self.assertEqual(first.expect, admin.expect)
            self.assertEqual(admin.request["$db"], "admin")
            total, count = limits[plan.name.split("_")[-1]]
            fields = {"ok": 1, "size": Long(total), "numObjects": count, "millis": Long(0),
                      "maxReached": count < 3, "estimate": False}
            check(first.expect, fields, {})
            for key in ("size", "numObjects", "millis"):
                wrong = dict(fields)
                wrong["alias"] = wrong.pop(key)
                with self.assertRaises(Violation):
                    check(first.expect, wrong, {})
            for wrong in ({"maxReached": count == 3}, {"size": total + 1}, {"numObjects": 0},
                          {"millis": -1}, {"estimate": True}):
                with self.assertRaises(Violation):
                    check(first.expect, {**fields, **wrong}, {})
            check(unrestricted.expect, {"ok": 1, "size": 384, "numObjects": 3, "millis": 1}, {})

    def test_inferred_bounds_preserve_the_selected_record(self):
        a, b, c, d = range_size.boundaries().steps[-4:]
        self.assertEqual(a.expect, c.expect)
        self.assertEqual(b.expect, d.expect)
        self.assertNotIn("keyPattern", d.request)
        self.assertEqual(a.expect.fields["size"].value, 64)
        self.assertEqual(b.expect.fields["size"].value, 128)

    def test_numeric_detail_does_not_leak_metadata_or_hide_cache(self):
        a, b, c = stats.details("test", {"numericOnly": True}).steps[-3:]
        pattern = b.expect.fields["wiredTiger"]
        check(pattern, {"cache": {}}, {})
        full = {"cache": {}, "creationString": "compressor", "metadata": {}}
        for step in (a, c):
            check(step.expect.fields["wiredTiger"], full, {})
        for wrong in ({}, full, {"cache": {}, "metadata": {}}, {"cache": {}, "creationString": ""}):
            with self.assertRaises(Violation):
                check(pattern, wrong, {})
