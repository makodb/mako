"""The explanation, view contents and eligible rows have independent checks."""

from dataclasses import replace
import unittest

import run
from mongo80 import sample_views as examples, stable_client
from mongo80.client import ComparedCall
from mongo80.terms import SampleExecution, ViewScan, Violation, check


class SampleViews(unittest.TestCase):
    def test_scan_must_be_on_the_winning_source_path(self):
        ns = "db.base"
        scan, alternative = ViewScan(ns), SampleExecution(ns, True)
        leaf = {"stage": "COLLSCAN"}

        def stages(winning, name="$sample"):
            planner = {"namespace": ns, "winningPlan": winning, "rejectedPlans": [leaf]}
            return [{"$cursor": {"queryPlanner": planner}}, {name: {"size": 7}}]

        for good in (leaf, {"queryPlan": leaf}, {"stage": "FETCH", "inputStage": leaf}):
            check(scan, stages(good), {})
        for bad in ({"stage": "IXSCAN", "filter": leaf}, {"stage": "FETCH", "inputStage": []},
                    {"stage": "FETCH", "inputStages": [], "inputStage": leaf}, {**leaf, "inputStage": leaf},
                    {"stage": "COLLSCAN", "queryPlan": {"stage": "IXSCAN"}}):
            with self.assertRaises(Violation):
                check(scan, stages(bad), {})
        cursor = stages({"stage": "MULTI_ITERATOR"}, "$sampleFromRandomCursor")
        check(alternative, cursor, {})
        with self.assertRaises(Violation):
            check(scan, cursor, {})
        with self.assertRaises(Violation):
            check(alternative, stages(leaf), {})

    def test_both_paths_keep_the_requested_definition_and_filtered_draw(self):
        for case, wire, c in zip(examples.CASES, examples.histories(), examples.clients(), strict=True):
            self.assertEqual([s.command for s in wire.steps], [
                "insert", "create", "listCollections", "explain", "aggregate", "collMod",
                "listCollections", "explain", "aggregate", "find"])
            for step, call in zip(wire.steps, c.steps, strict=True):
                self.assertEqual({k: v for k, v in step.request.items() if k != "$db"}, call.request["command"])
                self.assertNotEqual(step.request["$db"], call.request["database"])
            self.assertEqual("pipeline" in wire.steps[1].request, case[1] is not None)
            self.assertEqual(wire.steps[1].request.get("pipeline"), case[1])
            for pos, population in ((3, 400), (7, 200)):
                e, draw = wire.steps[pos:pos+2]
                self.assertEqual(e.request["explain"], {k: v for k, v in draw.request.items() if k != "$db"})
                self.assertIsInstance(e.expect.fields["stages"], ViewScan)
                self.assertEqual(e.review is not None, pos == 3)
                self.assertEqual(type(c.steps[pos]) is ComparedCall, pos == 3)
                rows = draw.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(len(rows.population), population)
                self.assertEqual(rows.count, 7)
                self.assertEqual(rows, c.steps[pos+1].expect.fields["reply"].fields["cursor"].fields["firstBatch"])
                if pos == 7:
                    self.assertTrue(all(r["group"] == 0 for r in rows.population))

    def test_independence_requires_a_complete_original_program(self):
        for p in (next(examples.histories()), next(stable_client.ordinary(examples.clients()))):
            for pos in (4, 8):
                self.assertTrue(run.independent_tail(p, pos))
                self.assertFalse(run.independent_tail(p, pos + 1))
                self.assertFalse(run.independent_tail(replace(p, steps=p.steps[:-1]), pos))
