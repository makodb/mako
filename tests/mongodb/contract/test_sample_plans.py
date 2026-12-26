"""Plan authority, threshold cases and the independent transactional draw."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import sample_plans as examples, sampling_cases, stable_client
from mongo80.aggregation import pipeline
from mongo80.terms import Sample, SampleExecution, Unsupported, Violation, check


class SamplePlans(unittest.TestCase):
    def test_bootstrap_precedes_the_transactions_in_both_schedules(self):
        for suite in ("sample-plans", "all"):
            plans = run.selected(suite, None)
            selected = [p for p in plans if p.profile == "replica"]
            self.assertEqual(selected[0].name, contract.replica.SETUPS["replica"])
            samples = [p for p in selected if p.name.startswith("transactions-plan_sample_")]
            self.assertEqual(samples, list(examples.histories()))

    def test_only_the_pipeline_selects_the_sampling_stage(self):
        for random in (True, False):
            wanted, other = "$sampleFromRandomCursor", "$sample"
            if not random:
                wanted, other = other, wanted
            predicate = SampleExecution("db.source", random)
            planner = {"namespace": "db.source", "winningPlan": {"stage": "COLLSCAN"},
                       "rejectedPlans": [{wanted: {}}]}
            cursor = {"$cursor": {"queryPlanner": planner}}
            chosen = {wanted: {"size": 3}}
            check(predicate, [cursor, chosen, {"$match": {"a": 1}}], {})
            for wrong in ([], [cursor], [cursor, {other: {}}], [cursor, {"$match": chosen}],
                          [cursor, {**chosen, other: {}}], [cursor, chosen, chosen], [cursor, cursor, chosen],
                          [cursor, chosen, {other: {}}], [cursor, {wanted: True}], [cursor, {"extra": 1, **chosen}],
                          [{"$cursor": {"queryPlanner": {**planner, "namespace": "wrong"}}}, chosen],
                          [{"$cursor": {"queryPlanner": {**planner, "winningPlan": {}}}}, chosen]):
                with self.assertRaises(Violation):
                    check(predicate, wrong, {})
            planner["winningPlan"] = {"queryPlan": {"stage": "COLLSCAN"}}
            check(predicate, [cursor, chosen], {})

    def test_both_thresholds_and_the_first_stage_condition(self):
        tests = list(zip(examples.histories(), stable_client.ordinary(examples.clients()), strict=True))
        self.assertEqual(len(tests), 11)
        eligibility = [False, True, True, True, False, False, False, False, False, False, False]
        for (wire, client), random in zip(tests, eligibility, strict=True):
            self.assertEqual(wire.profile, "replica")
            self.assertEqual([s.command for s in wire.steps],
                             ["insert", "explain", "startSession", "aggregate", "abortTransaction",
                              "find", "endSessions"])
            explain, operation = wire.steps[1], wire.steps[3]
            self.assertEqual(explain.expect.fields["stages"].random_cursor, random)
            self.assertEqual(explain.request["explain"]["pipeline"], operation.request["pipeline"])
            self.assertIs(operation.request["startTransaction"], True)
            self.assertIs(operation.request["autocommit"], False)
            self.assertEqual(wire.steps[4].request["txnNumber"], operation.request["txnNumber"])
            self.assertEqual(wire.steps[4].request["lsid"], operation.request["lsid"])
            self.assertEqual(client.profile, "standalone")
            self.assertEqual([s.command for s in client.steps], ["insert", "explain", "aggregate", "find"])
            call = client.steps[1]
            self.assertEqual(call.expect.fields["reply"].fields["stages"].random_cursor, random)
            self.assertEqual(call.request["command"]["explain"]["pipeline"], client.steps[2].request["pipeline"])
            rows = operation.expect.fields["cursor"].fields["firstBatch"]
            self.assertIsInstance(rows, Sample)
            self.assertEqual(rows, client.steps[2].expect.fields["rows"])
            self.assertEqual(len(wire.steps[5].expect.fields["cursor"].fields["firstBatch"]), len(rows.population))

    def test_equal_cutoff_review_keeps_both_other_conditions_and_the_c_event(self):
        seen = []
        for wire, c in zip(examples.histories(), stable_client.ordinary(examples.clients()), strict=True):
            w, d = wire.steps[1], c.steps[1]
            if not w.review:
                self.assertIsNone(getattr(d, "review", None))
                continue
            seen.append(wire.name)
            self.assertFalse(w.expect.fields["stages"].random_cursor)
            self.assertTrue(w.review.expect.fields["stages"].random_cursor)
            self.assertEqual(w.review.rule, "sample.cutoff_equal")
            self.assertEqual(d.review.rule, "client.sample_cutoff_equal")
            self.assertEqual(d.review.expect.fields["events"], d.expect.fields["events"])
            self.assertFalse(d.expect.fields["reply"].fields["stages"].random_cursor)
            self.assertTrue(d.review.expect.fields["reply"].fields["stages"].random_cursor)
        self.assertEqual(seen, ["transactions-plan_sample_1000_50", "transactions-plan_sample_120_6"])

    def test_fractional_size_preserved_and_readback_independent(self):
        h = next(stable_client.ordinary([sampling_cases.fraction_client()]))
        before = [step.request["pipeline"][0]["$sample"]["size"] for step in h.steps[1:-2]]
        self.assertEqual([(type(n), n) for n in before], [(type(n), n) for n in sampling_cases.SIZES])
        invalid = h.steps[-2]
        self.assertEqual(invalid.request["command"]["pipeline"], [sampling_cases.draw(1.5)])
        self.assertFalse(invalid.expect.fields["success"])
        self.assertIn("cursor", invalid.expect.fields["reply"].absent)
        self.assertEqual(h.steps[-1].expect.fields["rows"], sampling_cases.population())
        self.assertEqual([n for n in range(1, len(h.steps)) if run.independent_tail(h, n)], [len(h.steps) - 1])
        changed = replace(invalid, request={})
        self.assertFalse(run.independent_tail(replace(h, steps=(*h.steps[:-2], changed, h.steps[-1])),
                                              len(h.steps) - 1))

    def test_filter_must_hold_for_every_candidate(self):
        _, rows, stages = examples.inputs(100, 4, False)
        draw = pipeline(rows, stages, set())
        self.assertEqual(draw.count, 4)
        self.assertEqual(draw.population, rows)
        rows[-1]["a"] = -1
        with self.assertRaisesRegex(Unsupported, "identity match"):
            pipeline(rows, stages, set())

    def test_continuation_requires_the_original_explain_and_exact_history(self):
        for h in (next(examples.histories()), next(stable_client.ordinary(examples.clients()))):
            self.assertTrue(run.independent_tail(h, 2))
            self.assertFalse(run.independent_tail(h, 1))
            changed = replace(h.steps[1], request={**h.steps[1].request, "comment": "other"})
            self.assertFalse(run.independent_tail(replace(h, steps=(h.steps[0], changed, *h.steps[2:])), 2))
