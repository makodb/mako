from copy import deepcopy
import unittest

import sources
from mongo80 import dbrefs as model
from mongo80.terms import Long, Unsupported, Violation, check


class DBRefTests(unittest.TestCase):
    def test_all_prose_examples(self):
        rows = sources.rows("dbrefs")
        self.assertEqual((len(rows), sum(len(r["lines"]) for r in rows)), (19, 38))
        self.assertEqual([r["history"] for r in rows], [p.name for p in model.histories()[:19]])
        self.assertEqual([r["lines"]["expected"] for r in rows if "expected" in r["lines"]], list(range(264, 269)))
        self.assertEqual(len({p.name for p in model.histories()}), 33)

    def test_field_presence_and_types(self):
        self.assertTrue(model.valid({"$ref": "", "$id": None, "$db": ""}))
        for doc in (*model.CASES["missing"], *model.CASES["type"], *model.PROBES["null_db"]):
            self.assertFalse(model.valid(doc))
            with self.assertRaises(Unsupported):
                model.normalize(doc)
        for doc in model.PROBES["identity"]:
            self.assertEqual(model.pairs(model.normalize(doc)), model.pairs(doc))
        self.assertIs(type(model.PROBES["identity"][0]["$id"]), Long)

    def test_original_order_and_model_order_have_separate_observations(self):
        case = model.program("reorder", 5, model.CASES["reorder"][-1]).steps[0]
        self.assertNotIn("construct", case.request)
        expected = case.expect.fields
        self.assertEqual([k for k, _ in expected["stored"]], ["foo", "$ref", "$id", "$db", "bar"])
        self.assertEqual([k for k, _ in expected["encoded"]], ["$ref", "$id", "$db", "foo", "bar"])
        check(case.expect, deepcopy(expected), {})
        for wrong in ({"stored": expected["encoded"]}, {"encoded": expected["stored"]},
                      {"exposed": expected["exposed"][:-1]}, {"sameBytes": False}):
            with self.assertRaises(Violation):
                check(case.expect, {**expected, **wrong}, {})

    def test_optional_database_is_distinct_from_omission(self):
        case = model.program("null_db", 1, model.PROBES["null_db"][0]).steps[0]
        self.assertFalse(case.expect.fields["typed"])
        self.assertEqual(case.expect.fields["encoded"][-1], ["$db", None])
        self.assertNotIn("construct", case.request)

    def test_resolution_is_explicit_and_database_bound(self):
        for name, target in (("local", "refs"), ("named", "db0"), ("missing", "refs"), ("foreign", None)):
            out = model.dereference(name, 0).steps[0].expect.fields
            self.assertEqual([e["databaseName"] for e in out["events"]], ["refs"] + ([target] if target else []))
            if name == "missing":
                self.assertIsNone(out["resolved"])
            if target is None:
                self.assertTrue(out["databaseError"])
                self.assertNotIn("resolved", out)

    def test_release_validation_offsets(self):
        rows = sources.rows("dbref_validation")
        self.assertEqual((len(rows), sum(r["valid"] for r in rows)), (17, 8))
        self.assertEqual(sum(r["flags"] == 6 for r in rows), 3)
        for p, row in zip(model.validations(rows), rows, strict=True):
            plain, flagged = p.steps
            self.assertEqual(plain.request["source"], flagged.request["source"])
            self.assertEqual(plain.request["flags"], 0)
            self.assertTrue(plain.expect.fields["value"]["accepted"])
            raw = plain.request["source"].data
            self.assertEqual(int.from_bytes(raw[:4], "little"), len(raw))
            expected = flagged.expect.fields["value"]
            self.assertEqual(expected["accepted"], row["valid"])
            if row["valid"]:
                self.assertNotIn("offset", expected)
            else:
                self.assertLess(expected["offset"], len(raw))
                self.assertEqual(expected["code"], 2)
                self.assertTrue(expected["message"])
                with self.assertRaises(Violation):
                    check(expected, {**expected, "offset": expected["offset"] + 1}, {})
