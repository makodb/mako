import unittest
from dataclasses import replace

import bsoncodec
import run
from mongo80 import bulk_sizes as b, stable_client
from mongo80.terms import Long


class ClientBulkSize(unittest.TestCase):
    def test_budget_is_combined_bson_without_array_keys(self):
        for extra in (0, 1, 512):
            args = b.vector("check", extra)
            parts = list(b.batches(args))
            docs = [op for part in parts for op in part["ops"]]
            tables = {info["ns"] for part in parts for info in part["nsInfo"]}
            body = {k: v for k, v in parts[0].items() if k not in ("ops", "nsInfo")}
            count = len(bsoncodec.encode(body))
            for op in docs:
                row = op["document"]
                # Count the payload once, independently of the symbolic encoder.
                empty = {**op, "document": {**row, "payload": ""}}
                count += len(bsoncodec.encode(empty)) + row["payload"].size
            count += sum(len(bsoncodec.encode({"ns": ns})) for ns in tables)
            self.assertEqual(count, 48_000_000 - 1000 + extra)
            self.assertEqual([len(p["ops"]) for p in parts], [2, 1] if extra else [3])
            if extra:
                self.assertEqual(parts[1]["nsInfo"], parts[0]["nsInfo"][1:])
                self.assertEqual(parts[1]["ops"][0]["insert"], 0)

    def test_public_and_release_require_exact_events_and_global_indexes(self):
        for h, counts in zip(b.clients(), [(1, 1), (2, 1), (2, 2), (2, 2)], strict=True):
            first, a, c = h.steps
            for e, n in zip((first.expect, first.review.expect), counts):
                self.assertEqual(len(e.fields["events"]), n)
                result = e.fields["result"]
                self.assertIs(type(result["insertedCount"]), Long)
                self.assertEqual(result["insertedCount"], 3)
                if first.request["verboseResults"]:
                    self.assertEqual(result["insertResults"], {str(i): {"insertedId": i} for i in range(3)})
                else:
                    self.assertNotIn("insertResults", result)
            self.assertEqual(a.expect.fields["rows"], [{"_id": 0}])
            self.assertEqual(c.expect.fields["rows"], [{"_id": 1}, {"_id": 2}])

    def test_only_registered_independent_reads_remain_after_mismatch(self):
        for h in stable_client.ordinary(b.clients()):
            self.assertTrue(run.independent_tail(h, 1))
            self.assertTrue(run.independent_tail(h, 2))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[::-1]), 1))
            self.assertFalse(run.independent_tail(h, 3))
