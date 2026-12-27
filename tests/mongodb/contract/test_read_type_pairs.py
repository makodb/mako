from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import option_pairs as cases, stable_client
from mongo80.terms import Binary, Long, Violation, check, same_pattern


class ReadTypeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.histories(driver=True)))

    def test_all_four_field_tables_have_one_contrast_per_path(self):
        _, manual = ledger.options(self.raw)
        selected = {k: manual[k] for k in cases.READS}
        index = option_evidence.planned(selected, self.raw)
        self.assertEqual((index["cells"], index["distinct"]), (49, 49))
        self.assertEqual((len(self.raw), len(self.client)), (49, 49))
        self.assertEqual(index["totals"]["typePair"], {"planned": 45})
        for row in index["options"]:
            self.assertIn("accepted", row)
            if row["path"] == "comment":
                self.assertNotIn("invalidType", row)
                self.assertNotIn("valuePair", row)
                self.assertEqual(row["accepted"]["planned"], 2)
            else:
                # The source read repeats the sorted control for find.sort.
                # There is still only one invalid occurrence and one path.
                repeated = (row["command"], row["path"]) == ("find", "sort")
                self.assertEqual(row["invalidType"]["planned"], 1)
                self.assertEqual(row["typePair"]["planned"], 2 if repeated else 1)
                witness = row["typePair"]["example"]
                self.assertEqual(witness["step"], 2)
                self.assertIn(witness["control"], (3, 4))

    def test_pair_keeps_other_fields_and_postconditions_on_both_paths(self):
        for raw, driver in zip(self.raw, self.client, strict=True):
            self.assertEqual(driver.name, "driver-" + raw.name)
            self.assertEqual(raw.steps[0].command, "insert")
            self.assertEqual(raw.steps[-1].command, "find")
            for a, b in zip(raw.steps, driver.steps, strict=True):
                self.assertEqual(a.command, b.command)
                self.assertEqual(b.request["api"], "mongoc_database_command_simple")
                self.assertIn("client.option_pair", b.rules)
                request = dict(a.request)
                db = request.pop("$db")
                self.assertEqual(b.request["database"], db)
                self.assertNotEqual(a.request[a.command], b.request["command"][b.command])
                for key in request:
                    if key != a.command and key != "pipeline":
                        self.assertTrue(same_pattern(request[key], b.request["command"][key]))
                self.assertEqual(b.expect.fields["success"], a.invalid_type is None)
            broken = raw.steps[1]
            named = broken.invalid_type
            if named:
                self.assertIsInstance(broken.request[named], Binary)
                control = raw.steps[2 if len(raw.steps) == 4 else 3]
                self.assertTrue(option_evidence.only_change(broken.request, control.request, named))
                check(broken.expect, {"ok": 0, "code": 14, "errmsg": "wrong type"}, {})
                for error in ({"ok": 1}, {"ok": 0, "code": 0, "errmsg": "none"},
                              {"ok": 0, "code": 14, "errmsg": "wrong", "cursor": {}}):
                    with self.assertRaises(Violation):
                        check(broken.expect, error, {})
            else:
                self.assertIsInstance(broken.request["comment"], dict)
                self.assertIsInstance(raw.steps[2].request["comment"], str)

    def test_output_is_empty_after_failure_then_contains_the_selected_row(self):
        outputs = [raw for raw in self.raw if len(raw.steps) > 4]
        self.assertEqual(len(outputs), 2)
        for raw in outputs:
            self.assertEqual([s.command for s in raw.steps],
                             ["insert", "aggregate", "find", "aggregate", "find", "find"])
            before, after = raw.steps[2], raw.steps[4]
            self.assertEqual(before.request, after.request)
            self.assertEqual(before.request["find"], raw.steps[1].request["pipeline"][-1]["$merge"]["into"])
            ns = "contract." + before.request["find"]
            empty = {"ok": 1, "cursor": {"id": Long(0), "ns": ns, "firstBatch": []}}
            filled = {"ok": 1, "cursor": {**empty["cursor"], "firstBatch": cases.ROWS[:1]}}
            check(before.expect, empty, {})
            check(after.expect, filled, {})
            for expected, wrong in ((before.expect, filled), (after.expect, empty)):
                with self.assertRaises(Violation):
                    check(expected, wrong, {})

    def test_independent_suffix_rejects_a_substituted_read(self):
        for plans in (self.raw, self.client):
            plan = next(p for p in plans if p.name.endswith("_writeConcern"))
            self.assertFalse(run.independent_tail(plan, 1))
            self.assertTrue(run.independent_tail(plan, 2))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1] + plan.steps[2:3]), 2))
