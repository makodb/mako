from copy import deepcopy
import unittest

import bsoncodec
import sources
from mongo80 import uuid_binary as model
from mongo80.terms import Binary, Unsupported, Violation, check


class UUIDCodecTests(unittest.TestCase):
    def test_four_vectors_thirteen_sites_and_c_binary_roundtrip(self):
        rows = sources.rows("uuid_vectors")
        self.assertEqual((len(rows), sum(len(r["lines"]) for r in rows)), (4, 13))
        self.assertEqual(len({(r["subtype"], r["payload"]) for r in rows}), 4)
        refs = {p.name for p in model.histories()}
        for row, plan in zip(rows, model.local(), strict=True):
            self.assertEqual(row["local"], plan.name)
            self.assertTrue({row["write"], *row["read"]} <= refs)
            write, read = plan.steps
            raw = write.expect.fields["value"]["document"]
            self.assertEqual(read.request["source"], raw)
            data = bytes.fromhex(row["payload"])
            self.assertEqual(bsoncodec.decode(raw.data), {"v": Binary(data, row["subtype"])})
            self.assertEqual(read.expect.fields["value"], {"payload": Binary(data), "subtype": row["subtype"]})

    def test_permutations(self):
        for fmt in model.FORMATS:
            data = bytes(range(16))
            self.assertEqual(model.order(model.order(data, fmt), fmt), data)
        for data, fmt in ((b"x" * 15, "standard"), (bytes(16), "charpLegacy")):
            with self.assertRaises(Unsupported):
                model.order(data, fmt)

    def test_explicit_and_implicit_defaults(self):
        checks = [p.steps[0] for p in model.histories() if p.steps[0].command == "insert"]
        self.assertEqual(len(checks), 6)
        self.assertEqual(sum(len(p.expect["decoded"]) for p in checks), 24)
        default = checks[0].expect
        self.assertEqual(default["encoded"], model.vector("standard"))
        self.assertTrue(default["serializationError"])
        self.assertEqual(default["stored"], [])
        self.assertEqual(checks[-1].expect["encoded"], {"error": True})
        self.assertEqual(sum(v.get("error", False) for p in checks for v in p.expect["decoded"].values()), 13)
        for p in checks:
            with self.assertRaises(Violation):
                check(p.expect, {**p.expect, "serializationError": not p.expect["serializationError"]}, {})

    def test_decoded_type_and_raw_data_are_separate_obligations(self):
        cases = {p.name: p.steps[0].expect for p in model.histories() if p.steps[0].command == "find"}
        self.assertEqual(len(cases), 18)
        row = cases["uuid_read_csharpLegacy_javaLegacy"]
        self.assertEqual(row["decoded"]["legacy"], {"uuid": "4455667722330011ffeeddccbbaa9988"})
        for expected in cases.values():
            wrong = deepcopy(expected)
            wrong["stored"]["legacy"] = wrong["stored"]["standard"]
            with self.assertRaises(Violation):
                check(expected, wrong, {})
            with self.assertRaises(Violation):
                check(expected, {**expected, "decoded": {}}, {})
