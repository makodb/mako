from collections import Counter
import unittest

import bsoncodec
import contract
from mongo80 import corpus_storage as model
from mongo80.terms import CorpusDocument, Unsupported, Violation, check
import sources


class CorpusStorage(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("bson_corpus")
        cls.raw, cls.client = model.histories(cls.rows)

    def test_complete_inventory_in_each_path(self):
        expected = Counter(bytes.fromhex(r["canonical_bson"]) for r in self.rows if r["group"] == "valid")
        self.assertEqual(sum(expected.values()), 737)
        self.assertEqual(contract.compile_plans(model.SUITE), [*self.raw, *self.client])
        self.assertEqual((len(self.raw), len(self.client)), (32, 32))
        for programs, client in ((self.raw, False), (self.client, True)):
            seen = Counter()
            for p in programs:
                cmd = p.steps[0].request
                docs = (cmd["command"] if client else cmd)["documents"]
                for d in docs:
                    seen[d["specimen"].data] += 1
                if len(p.steps) == 2:
                    result = p.steps[1].expect.fields
                    if client:
                        result = result["reply"].fields
                    self.assertEqual(result["cursor"].fields["firstBatch"], docs)
            self.assertEqual(seen, expected)

    def test_subtype_seven_is_a_column_on_the_server(self):
        invalid, = (r for r in self.rows if r.get("canonical_bson") == model.NONCOLUMN)
        with self.assertRaises(Unsupported):
            model.column(dict(invalid, index=10), "wire")
        reject, empty, control, confirm = self.raw[-1].steps
        self.assertEqual(reject.expect.fields["code"], 378)
        self.assertIn("writeErrors", reject.expect.absent)
        self.assertEqual(empty.expect.fields["cursor"].fields["firstBatch"], [])
        self.assertEqual(control.request["documents"], [{"_id": 9, "x": model.COLUMN}])
        self.assertEqual(confirm.expect.fields["cursor"].fields["firstBatch"], control.request["documents"])
        error = self.client[-1].steps[0].expect.fields
        self.assertFalse(error["success"])
        self.assertEqual(error["error"].fields["code"], 378)
        self.assertEqual(error["error"].fields["domain"], "server")

    def test_bytes_only_in_registered_envelopes(self):
        code = next(r for r in self.rows if r["suite"] == "code" and r["index"] == 5 and r["group"] == "valid")
        sample = CorpusDocument(bytes.fromhex(code["canonical_bson"]))
        doc = {"_id": 1, "specimen": sample}
        raw = bsoncodec.encode(doc)
        self.assertEqual(bsoncodec.decode(raw, corpus=True), doc)
        with self.assertRaisesRegex(Violation, "embedded NUL"):
            bsoncodec.decode(raw)
        with self.assertRaisesRegex(Violation, "embedded NUL"):
            bsoncodec.decode(bsoncodec.encode({"other": sample}), corpus=True)
        with self.assertRaisesRegex(ValueError, "unregistered"):
            bsoncodec.encode({"specimen": CorpusDocument(bsoncodec.encode({"notACase": 1}))})
        start = raw.index(sample.data)
        for damaged in (raw[:start] + bsoncodec.i32(1) + raw[start+4:], raw[:-2] + b"x\0"):
            with self.assertRaisesRegex(Violation, "corpus document"):
                bsoncodec.decode(damaged, corpus=True)

    def test_nan_payload_difference_fails(self):
        doubles = [CorpusDocument(bytes.fromhex(r["canonical_bson"])) for r in self.rows
                   if r["suite"] == "double" and r.get("lossy")]
        a, b = doubles
        with self.assertRaises(Violation):
            check(a, b, {})
