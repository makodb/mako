import unittest
from dataclasses import replace

import crud_report
import sources
from mongo80 import crud_pairs, crud_surface
from mongo80.terms import Unsupported


class ArgumentEvidence(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.table = crud_surface.index(sources.rows("crud_bindings"))
        cls.plans = crud_report.selected(cls.table)
        cls.result = {"passedHistories": len(cls.plans), "failures": [], "inapplicable": [], "blocked": []}

    def test_one_late_failure_removes_only_that_single_pair(self):
        rows = crud_report.paired(self.table, self.plans, self.result)
        self.assertEqual(len(rows), 184)
        self.assertTrue(all(r["passed"] for r in rows))
        target, = [r for r in rows if r["key"] == "Collection.updateOne" and r["field"] == "upsert"]
        self.assertEqual(target["set"]["step"], 2)
        changed = {**self.result, "passedHistories": len(self.plans) - 1,
                   "failures": [{"history": target["set"]["name"], "step": 3}]}
        rows = crud_report.paired(self.table, self.plans, changed)
        item, = [r for r in rows if not r["passed"]]
        self.assertEqual((item["key"], item["field"]), (target["key"], target["field"]))
        self.assertTrue(item["omit"]["passed"])
        self.assertFalse(item["set"]["passed"])

    def test_incomplete_schedules_and_unknown_histories_cannot_earn_credit(self):
        for updates in ({"failures": [{"history": "missing"}]}, {"blocked": ["other"]}, {"inapplicable": [1]},
                        {"passedHistories": 1}):
            with self.assertRaises(ValueError):
                crud_report.paired(self.table, self.plans, {**self.result, **updates})
        changed = list(self.plans)
        plan = changed[-1]
        i, = [i for i, s in enumerate(plan.steps) if crud_pairs.VERSION in s.rules]
        step = replace(plan.steps[i], rules=tuple(r for r in plan.steps[i].rules if r != crud_pairs.VERSION))
        changed[-1] = replace(plan, steps=(*plan.steps[:i], step, *plan.steps[i+1:]))
        with self.assertRaises(Unsupported):
            crud_report.paired(self.table, changed, self.result)

    def test_partial_report_and_duplicate_keys_are_rejected(self):
        for data in (b'{"wholeSuite":false}', b'{"wholeSuite":true,"wholeSuite":true}'):
            with self.assertRaises(ValueError):
                crud_report.verify(data)
        with self.assertRaises(ValueError):
            list(crud_report.markdown("unreviewed", b"{}"))
