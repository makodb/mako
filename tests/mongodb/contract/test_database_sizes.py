import unittest

from mongo80 import database_sizes as sizes
from mongo80.terms import Long, Violation, check


class DatabaseSizes(unittest.TestCase):
    def test_truncation_and_width_above_the_binary64_boundary(self):
        size = Long((1 << 54) - 1)
        row = {"name": "db", "sizeOnDisk": size, "empty": False}
        expected = sizes.listing("db", "standalone", exists=True).expect
        doc = {"ok": 1, "databases": [row], "totalSize": size, "totalSizeMb": Long((1 << 34) - 1)}
        check(expected, doc, {})
        for changes in ({"totalSizeMb": Long(1 << 34)}, {"totalSize": Long(size - 1)},
                        {"databases": [{**row, "shards": {}}]}, {"databases": [{**row, "empty": True}]}):
            with self.assertRaises(Violation):
                check(expected, {**doc, **changes}, {})

    def test_shard_size_must_account_for_the_database(self):
        pattern = sizes.listing("db", "router", exists=True).expect
        row = {"name": "db", "sizeOnDisk": Long(2048), "empty": False, "shards": {"config": Long(2048)}}
        doc = {"ok": 1, "databases": [row], "totalSize": Long(2048), "totalSizeMb": Long(0)}
        check(pattern, doc, {})
        for shards in ({"config": Long(2047)}, {}, {"config": 2048, "other": 0}):
            with self.assertRaises(Violation):
                check(pattern, {**doc, "databases": [{**row, "shards": shards}]}, {})
        with self.assertRaises(Violation):
            check(pattern, {**doc, "totalSizeMb": 0}, {})
