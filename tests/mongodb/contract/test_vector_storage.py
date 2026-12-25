import unittest

import bsoncodec
import contract
from mongo80 import bson_vectors as model
from mongo80.terms import Binary, Violation, check
import sources
import vector_cases


class VectorStorage(unittest.TestCase):
    def setUp(self):
        self.rows = sources.rows("bson_vectors")

    def test_each_source_case_preserves_its_directions(self):
        self.assertEqual(len({(r["source"], r["line"]) for r in self.rows}), 23)
        self.assertEqual([sum(k in r for r in self.rows) for k in ("vector", "canonical_bson")], [21, 16])
        self.assertEqual(sum(r["valid"] for r in self.rows), 9)
        for r in self.rows:
            vector_cases.review(r)
            if "canonical_bson" in r:
                raw = bytes.fromhex(r["canonical_bson"])
                self.assertEqual(bsoncodec.decode(raw), {"vector": Binary(raw[17:-1], 9)})
                self.assertEqual(bsoncodec.encode(bsoncodec.decode(raw)), raw)
            with self.assertRaises(ValueError):
                vector_cases.review(dict(r, valid=not r["valid"]))

    def test_strict_array_encoder_and_canonical_bytes(self):
        pack = vector_cases.pack
        for items, pad in (([255], 7), ([128], 8), ([], 1), ([2.0], 0), ([True], 0), ([-1], 0)):
            with self.assertRaises(ValueError):
                pack("PACKED_BIT", items, pad)
        self.assertEqual(Binary(pack("PACKED_BIT", [128], 7), 9), model.PROSE[0])
        self.assertEqual(pack("INT8", [-128, 127], 0), bytes.fromhex("0300807f"))
        example = next(r for r in self.rows if r["valid"])
        for old, new in (("057665", "057664"), ("090300", "090301"), ("7F07", "7F09")):
            altered = example["canonical_bson"].replace(old, new)
            self.assertNotEqual(altered, example["canonical_bson"])
            with self.assertRaises(ValueError):
                vector_cases.review(dict(example, canonical_bson=altered))

    def test_opaque_comparison_never_masks_low_bits(self):
        raw, c = contract.compile_plans(model.SUITE)
        docs = model.documents(self.rows)
        self.assertEqual(len(docs), 20)
        self.assertEqual(raw, model.history(self.rows))
        self.assertEqual(c, model.client(self.rows))
        self.assertEqual(len(raw.steps), 23)
        self.assertEqual(raw.steps[0].expect, c.steps[0].expect.fields["reply"])

        def batch(step):
            return step.expect.fields["cursor"].fields["firstBatch"]

        def key(doc):
            b = doc["vector"]
            return len(b.data), b.subtype, b.data, doc["_id"]

        for s, t in zip(raw.steps[1:], c.steps[1:], strict=True):
            other = t.expect.fields["reply"].fields["cursor"].fields
            self.assertEqual(s.expect.fields["cursor"].fields["ns"], "contract.c_vectors_raw")
            self.assertEqual(other["ns"], "contract.c_vectors_command")
            self.assertEqual(batch(s), other["firstBatch"])
        self.assertEqual(batch(raw.steps[2]), sorted(docs, key=key))
        answers = {s.request["filter"]["vector"]["$eq"]: batch(s) for s in raw.steps[4:]}
        a, b, copy = model.PROSE
        self.assertEqual([r["case"] for r in answers[a]], ["b1", "b3"])
        self.assertEqual(answers[a], answers[copy])
        self.assertEqual([r["case"] for r in answers[b]], ["b2"])
        self.assertEqual([r["case"] for r in answers[Binary(a.data)]], ["generic"])
        with self.assertRaises(Violation):
            check(answers[a], [dict(x, vector=b) for x in answers[a]], {})
