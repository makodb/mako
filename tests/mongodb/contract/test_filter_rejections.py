"""Command and per-item failures have different reply and driver contracts."""

from dataclasses import replace
import unittest

import ledger
from mongo80 import filter_constraints, operator_trials
from mongo80.terms import Violation, check


class FilterRejections(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {p.name.removeprefix("constraint_"): p for p in filter_constraints.cases(driver=False)}
        cls.client = {p.name.removeprefix("constraint_"): operator_trials.monitored(p)
                      for p in filter_constraints.cases(driver=True)}

    def test_item_or_command_at_the_right_boundary(self):
        self.assertEqual(len(self.raw), 48)
        for name, plan in self.raw.items():
            entry = plan.steps[2]
            call = self.client[name].steps[2]
            command_error = "_atomic_" in name or name.endswith(("statement_outer", "statement_element"))
            self.assertEqual("writeErrors" in entry.expect.fields, not command_error)
            self.assertEqual("code" in entry.expect.fields, command_error)
            self.assertIs(call.expect.fields["success"], not command_error)
            self.assertEqual("error" in call.expect.fields, command_error)
            self.assertEqual(plan.steps[-1].command, "find")
            self.assertEqual(self.client[name].steps[-1].command, "find")

    def test_only_the_outer_container_is_a_manual_field_type_mismatch(self):
        plans = list(self.raw.values())
        totals, commands = ledger.options(plans)
        self.assertEqual(totals["invalidOccurrences"], 2)
        for name, path in (("update", "updates[].arrayFilters"), ("findAndModify", "arrayFilters")):
            row, = (r for r in commands[name]["fields"] if r["path"] == path)
            self.assertEqual(row["invalidOccurrences"], 1)
            self.assertTrue(row["typeChecked"])
        for prefix in ("statement", "atomic"):
            plan = self.raw["update_filtered_" + prefix + "_outer"]
            broken = replace(plan.steps[2], invalid_type=None)
            with self.assertRaisesRegex(ValueError, "arrayFilters expected array"):
                ledger.options([replace(plan, steps=(*plan.steps[:2], broken, plan.steps[-1]))])
            member = self.raw["update_filtered_" + prefix + "_element"]
            self.assertIsNone(member.steps[2].invalid_type)

    def test_each_distinct_failure_has_an_exact_code(self):
        codes = {"outer": 14, "element": 14, "unused": 9, "repeated": 9, "distinct": 9, "missing": 2,
                 "empty": 2, "mixed_index": 40, "mixed_first": 40, "text": 2, "script": 2, "expr": 224}
        for label, code in codes.items():
            for place in ("atomic", "statement"):
                step = self.raw[f"update_filtered_{place}_{label}"].steps[2]
                def response(value):
                    if place == "atomic" or label in ("outer", "element"):
                        return {"ok": 0, "errmsg": "failed", "code": value}
                    item = {"index": 0, "errmsg": "failed", "code": value}
                    return {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [item]}
                check(step.expect, response(code), {})
                with self.assertRaises(Violation):
                    check(step.expect, response(code + 1), {})

    def test_permitted_geo_error_choices_must_agree_across_reply_and_api(self):
        step = self.client["update_filtered_atomic_near"].steps[2]
        event = {"name": "findAndModify", "database": "contract", "command": step.request["command"]}
        for code in (2, 5626500):
            error = {"domain": "server", "code": code, "message": "bad geo"}
            good = {"events": [event], "success": False, "error": error,
                    "reply": {"ok": 0, "code": code, "errmsg": "bad geo"}}
            check(step.expect, good, {})
            with self.assertRaises(Violation):
                check(step.expect, {**good, "error": {**error, "code": 5626502 - code}}, {})
            with self.assertRaises(Violation):
                check(step.expect, {**good, "reply": {**good["reply"], "code": 40}}, {})

    def test_missing_array_equality_has_no_inserted_row(self):
        for marker in ("filtered", "all"):
            for place in ("atomic", "statement"):
                step = self.raw[f"update_{marker}_{place}_insert"].steps[-1]
                batch = step.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual([row["_id"] for row in batch], [1, 2])
                self.assertEqual(batch[1]["a"], [4, 1] if marker == "filtered" else [4, 4])
