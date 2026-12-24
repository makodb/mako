from itertools import product
import unittest

from mongo80 import bson_types, idl_callbacks, idl_inputs, schema_types as cases
from mongo80.terms import Decimal128, Long, Number
from mongo80.option_pairs import malformed
import sources


class SchemaTypes(unittest.TestCase):
    def test_names_are_not_query_type_groups_or_code_numbers(self):
        types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}
        field, = [f for f in types["EncryptedField"]["fields"] if f["name"] == "bsonType"]
        self.assertEqual(field["validator"]["callback"], idl_callbacks.BSON_NAME)
        self.assertEqual(len(set(cases.NAMES)), 21)
        self.assertEqual(len(set(cases.NAMES) - cases.EXCLUDED), 17)
        self.assertEqual(set(bson_types.CODES.values()), set(cases.NAMES))
        for value in (*cases.NAMES, *cases.INVALID.values(), 2, False):
            expected = idl_inputs.Form.CHECKED if value in cases.NAMES else idl_inputs.Form.OUTSIDE
            self.assertIs(idl_inputs.domain(field, value, types, {}), expected)
        self.assertIn("number", bson_types.ALIASES)
        self.assertNotIn("number", cases.NAMES)

    def test_cross_product_and_one_field_repair(self):
        subjects = list(cases.subjects())
        self.assertEqual(len(subjects), 100)
        self.assertEqual({args[1:] for args in subjects},
                         set(product(("equality", "range"), (*cases.NAMES, *cases.INVALID.values()), (False, True))))
        self.assertEqual(len(set(args[0].lower() for args in subjects)), len(subjects))
        for (label, mode, name, array), plan in zip(subjects, cases.histories(driver=False), strict=True):
            before, attempt, *rest = plan.steps
            self.assertEqual(before.command, "listCollections")
            item, = attempt.request["encryptedFields"]["fields"]
            self.assertEqual(item["bsonType"], name)
            self.assertEqual(type(item["queries"]) is list, array)
            query = item["queries"][0] if array else item["queries"]
            if mode == "range" and name in ("decimal", "double"):
                cls = Decimal128 if name == "decimal" else float
                self.assertIs(type(query["min"]), cls)
                self.assertIs(type(query["max"]), cls)
                self.assertEqual(query["precision"], 2)
            if mode == "range":
                self.assertIs(type(query["sparsity"]), Long)
            if name in cases.NAMES and cases.supported(mode, name):
                self.assertEqual(attempt.expect.fields["ok"], Number(1))
                self.assertEqual(len(rest), 1)
            else:
                self.assertEqual(attempt.expect.fields["ok"], Number(0))
                self.assertEqual(len(rest), 5)
                self.assertEqual({s.request["filter"]["name"] for s in rest[:3]},
                                 {"records", "enxcol_.records.esc", "enxcol_.records.ecoc"})
                restored = malformed(rest[-2].request, "encryptedFields.fields[].bsonType", name)
                self.assertEqual(restored, attempt.request)
            self.assertEqual(rest[-1].command, "listCollections")
