import unittest

import contract
from mongo80.explain import MODES, aggregate_step, pipeline_reply, seeded
from mongo80.terms import Bind, Contains, Elements, Kind, Number, Unsupported, Violation, check


class ExplainAggregateTests(unittest.TestCase):
    def setUp(self):
        self.plan = {"namespace": "db.c", "winningPlan": {"stage": "ROOT"}, "rejectedPlans": []}
        self.tree = {"ok": 1, "queryPlanner": dict(self.plan, optimizedPipeline=True)}
        self.cursor = {"$cursor": {"queryPlanner": self.plan}}
        self.staged = {"ok": 1, "stages": [self.cursor, {"$unwind": {"path": "$v"}}]}

    def test_optimized_and_staged_outputs_are_exclusive(self):
        for mode in ("inline", "queryPlanner"):
            result = pipeline_reply("db.c", mode, Number(2, True))
            for valid in (self.tree, self.staged):
                check(result, valid, {})
            for invalid in ({"ok": 1, "queryPlanner": self.plan},
                            {**self.tree, "stages": []}, {**self.tree, "cursor": {}},
                            {**self.staged, "queryPlanner": self.plan}, {"ok": 1, "stages": []},
                            {"ok": 1, "stages": [{}, self.cursor]}, {"ok": 1, "stages": [self.cursor, False]}):
                with self.assertRaises(Violation):
                    check(result, invalid, {})

    def test_stats_belong_to_the_query_tree(self):
        result = pipeline_reply("db.c", "executionStats", Number(2, True))
        stats = {"nReturned": 2, "totalKeysExamined": 0, "totalDocsExamined": 4,
                 "executionTimeMillis": 3, "executionStages": {"stage": "ROOT"}}
        check(result, {**self.tree, "executionStats": stats}, {})
        self.cursor["$cursor"]["executionStats"] = stats
        check(result, self.staged, {})
        stats["nReturned"] = 4
        for invalid in (self.staged, {**self.tree, "executionStats": stats}):
            with self.assertRaises(Violation):
                check(result, invalid, {})

    def test_array_head_cannot_bind_a_handle(self):
        pattern = Elements(Kind.DOCUMENT, first=Contains({"v": Bind("id", Kind.INTEGER)}))
        with self.assertRaises(ValueError):
            list(contract.handles(pattern))
        env = {}
        for value in ([], [{"v": 1}]):
            with self.assertRaises(Violation):
                check(pattern, value, env)
            self.assertEqual(env, {})

    def test_write_explanations_require_the_cursor_and_exact_output_stage(self):
        histories = [p for p in contract.compile_plans("explain") if p.name.startswith("explain_pipeline_output_")]
        self.assertEqual(len(histories), len(MODES))
        self.assertTrue(all([s.command for s in h.steps] == ["insert", "explain", "listCollections", "find"]
                            for h in histories))
        self.assertFalse(contract.mandatory_reviews(histories, contract.rulebook()))
        m = seeded("out")
        for mode in MODES:
            step = aggregate_step(m, mode, output=True)
            self.assertEqual(step.request["explain"]["pipeline"][-1], {"$out": "sink"})
            self.assertEqual("verbosity" in step.request, mode is not None)
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0}, {})
            cursor = {"queryPlanner": dict(self.plan, namespace=m.database + ".items")}
            if mode != "queryPlanner":
                check(step.review.expect, {"ok": 0}, {})
                cursor["executionStats"] = {"nReturned": 3, "totalKeysExamined": 0, "totalDocsExamined": 5,
                                             "executionTimeMillis": 1, "executionStages": {"stage": "ROOT"}}
            else:
                self.assertIsNone(step.review)
            first = {"$cursor": cursor}
            last = {"$out": {"db": m.database, "coll": "sink"}}
            check(step.expect, {"ok": 1, "stages": [first, last]}, {})
            for stages in ([first], [last, first], [first, {"$out": {"db": "wrong", "coll": "sink"}}]):
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1, "stages": stages}, {})
            merged = aggregate_step(m, mode, merge=True)
            end = {"$merge": {"into": last["$out"], "on": "_id", "whenMatched": "replace", "whenNotMatched": "insert"}}
            check(merged.expect, {"ok": 1, "stages": [first, end]}, {})
            with self.assertRaises(Violation):
                check(merged.expect, {"ok": 1, "stages": [first, last]}, {})
        with self.assertRaises(Unsupported):
            aggregate_step(m, "inline", output=True)
        self.assertEqual(len(m.steps), 1)

    def test_strict_api_checks_presence_and_normal_false_returns_a_cursor(self):
        plan, = [h for h in contract.compile_plans("explain") if h.name == "explain_pipeline"]
        strict = [s for s in plan.steps if "aggregate.strict_explain" in s.rules]
        self.assertEqual([s.request["explain"] for s in strict], [True, False])
        for step in strict:
            self.assertEqual(step.expect.fields["codeName"], "APIStrictError")
            self.assertIs(step.request["apiStrict"], True)
        plain, = [s for s in plan.steps if "aggregate.normal" in s.rules]
        self.assertIn("cursor", plain.expect.fields)
        inline = [s for s in plan.steps if "aggregate.explain" in s.rules]
        self.assertTrue(all("cursor" not in step.request for step in inline))
