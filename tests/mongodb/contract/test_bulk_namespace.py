from dataclasses import replace
import unittest

import bsoncodec
import contract
from mongo80 import bulk_namespace as b, stable_client
from mongo80.terms import ObjectId, Unsupported


class NamespaceCharge(unittest.TestCase):
    def test_public_arithmetic_with_real_bson(self):
        def size(value):
            return len(bsoncodec.encode(value))

        self.assertEqual(size({"bulkWrite": 1, "ordered": True, "errorsOnly": True}), 43)
        self.assertEqual(size({"ns": "db.coll"}), 21)
        self.assertEqual(size({"ns": b.SECOND}), 217)
        lens = b.lengths("db.coll")
        self.assertEqual(lens, b.lengths("db.same"))
        self.assertEqual(lens, [16777216 - 57, 16777216 - 57, (48000000 - 1122) % 16777216 - 57, 1])
        rows = b.history(True).steps[1].request["models"]
        sizes = [size({"insert": 0, "document": {"_id": ObjectId(bytes(12)), **m["insertOne"]["document"]}})
                 for m in rows]
        self.assertEqual(sizes, [57 + n for n in lens])
        self.assertEqual(1000 + 43 + 21 + sum(sizes), 48000000)

    def test_local_indexes_and_destination_totals(self):
        for new, expected in ((False, [4]), (True, [3, 1])):
            p, = stable_client.ordinary([b.history(new)])
            _, bulk, *reads = p.steps
            events = bulk.expect.fields["events"]
            self.assertEqual([len(e["command"].fields["ops"]) for e in events], expected)
            self.assertEqual([s.expect.fields["reply"].fields["n"].value for s in reads], expected)
            for e, read in zip(events, reads, strict=True):
                ns = read.request["database"] + "." + read.request["command"]["count"]
                self.assertEqual(e["command"].fields["nsInfo"], [{"ns": ns}])
                self.assertTrue(all(op["insert"] == 0 for op in e["command"].fields["ops"]))
            with self.assertRaisesRegex(ValueError, "invalid bulk namespace"):
                contract.validate([replace(p, steps=p.steps[:-1])], contract.rulebook(), "client")
        with self.assertRaises(Unsupported):
            b.history(1)
