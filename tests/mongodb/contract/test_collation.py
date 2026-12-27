import unittest

import contract
from mongo80 import collation
from mongo80.collation_cases import french
from mongo80.terms import Unsupported, Violation, check


class CollationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.histories = {p.name: p.steps for p in contract.compile_plans("collation")}

    def rows(self, suffix):
        return [s.expect.fields["cursor"].fields["firstBatch"]
                for s in self.histories["collation_" + suffix] if s.command in ("find", "aggregate")]

    def test_documented_equalities_and_case_level(self):
        rows = self.rows("strength")
        self.assertEqual([[r["_id"] for r in result] for result in rows],
                         [[1, 2, 3], [1, 2, 3, 4], [2, 3], [2], [1, 2, 4], [2], [2], [2]])
        with self.assertRaises(Violation):
            check(rows[0], [{**r, "category": "cafe"} for r in rows[0]], {})

    def test_numeric_order_preserves_strings_and_tie_breaks(self):
        rows = self.rows("numbers")
        self.assertEqual([[r["_id"] for r in result] for result in rows],
                         [[3, 0, 4, 2, 1], [1, 2, 0, 4, 3], [3, 2, 1, 0, 4], [0, 4, 1, 2, 3]])
        self.assertTrue(all(type(r["label"]) is str for result in rows for r in result))

    def test_explicit_operation_scope_and_unique_index_override(self):
        self.assertEqual(list(map(len, self.rows("default"))), [4, 4, 1, 1, 2, 2])
        initial, after, final = self.rows("writes")
        for name, expected in [("broad", [1, 2, 3, 4]), ("exact", [2]), ("foldCase", [2, 3])]:
            self.assertEqual([d["_id"] for d in initial if name in d], expected)
        self.assertEqual([d["_id"] for d in after if "last" in d], [3])
        self.assertEqual([d["_id"] for d in final], [5])
        for name, count in (("binary", 2), ("inherited", 1), ("override", 1)):
            self.assertEqual(len(self.rows(name)[0]), count)
        self.assertEqual([r["_id"] for r in self.rows("reopen")[-1]], [1, 2])
        self.assertEqual(self.histories["collation_build"][1].expect.fields["code"].value, 11000)

    def test_write_collation_belongs_to_one_operation(self):
        for call in self.histories["driver-collation"]:
            if call.command not in ("update", "delete"):
                continue
            pattern = call.expect.fields["events"][0]["command"]
            item = pattern.fields[call.command + "s"][0]
            self.assertIn("collation", pattern.absent)
            self.assertIn("collation", item.fields)
            with self.assertRaises(Violation):
                check(item, {k: v for k, v in item.fields.items() if k != "collation"}, {})

    def test_no_prediction_outside_documented_comparison_subset(self):
        for mode in ({}, french(True), french(4), french(2, caseLevel=1), {"locale": "nl"}):
            with self.assertRaises(Unsupported):
                collation.validate(mode)
        for text in ("-1", "02", "0.1", "2e3", "١", "A"):
            with self.assertRaises(Unsupported):
                collation.sort_key(text, {"locale": "en_US", "numericOrdering": True})
        with self.assertRaises(Unsupported):
            collation.matcher({"x": "e\u0301"}, set(), french())
