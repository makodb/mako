from copy import deepcopy
import unittest

import contract
from mongo80.explain import MODES, explain, reply, seeded, writes
from mongo80.terms import Kind, Number, Unsupported, Violation, check


class ExplainTests(unittest.TestCase):
    def setUp(self):
        self.plan = {"namespace": "test.items", "winningPlan": {"stage": "ROOT"}, "rejectedPlans": []}
        self.stats = {"nReturned": 2, "totalKeysExamined": 0, "executionTimeMillis": 0,
                      "totalDocsExamined": 5, "executionStages": {"stage": "ROOT"}}

    def test_selected_plan_has_the_expected_namespace_and_a_root(self):
        expected = reply("test.items", "queryPlanner", Kind.NONNEGATIVE)
        for root in ({"stage": "ROOT"}, {"queryPlan": {"stage": "OTHER"}}):
            check(expected, {"ok": 1, "queryPlanner": {**self.plan, "winningPlan": root}}, {})
        for change in ({"namespace": "other.items"}, {"winningPlan": {}}, {"rejectedPlans": [False]}):
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "queryPlanner": {**self.plan, **change}}, {})
        with self.assertRaises(Violation):
            check(expected, {"ok": 1, "queryPlanner": self.plan, "executionStats": self.stats}, {})

    def test_returned_cardinality_is_not_the_documents_examined(self):
        m = seeded("window")
        inner = {"find": "items", "filter": {"v": {"$gte": 20}}, "sort": {"_id": 1}, "skip": 2}
        expected = explain(m, inner, "executionStats").expect.fields["executionStats"]
        check(expected, self.stats, {})
        for change in ({"nReturned": 5}, {"totalKeysExamined": -1}, {"executionSuccess": False},
                       {"executionTimeMillis": False}, {"allPlansExecution": []}):
            with self.assertRaises(Violation):
                check(expected, {**self.stats, **change}, {})

    def test_default_requires_partial_statistics_when_there_is_competition(self):
        for mode in (None, "allPlansExecution"):
            expected = reply("test.items", mode, Number(2, True))
            sample = {"ok": 1, "queryPlanner": self.plan, "executionStats": self.stats}
            check(expected, sample, {})
            competing = {**sample, "queryPlanner": {**self.plan, "rejectedPlans": [{"stage": "OTHER"}]}}
            with self.assertRaises(Violation):
                check(expected, competing, {})
            for partial in ([], [1]):
                with self.assertRaises(Violation):
                    check(expected, {**competing, "executionStats": {
                        **self.stats, "allPlansExecution": partial}}, {})
            check(expected, {**competing, "executionStats": {
                **self.stats, "allPlansExecution": [{"nReturned": 1}, {"nReturned": 2}]}}, {})

    def test_hypothetical_writes_are_effectful_only_on_a_copy(self):
        m = seeded("private")
        state = deepcopy(m.state)
        for change in writes(m.collection):
            for mode in MODES:
                self.assertIn("explain.write", explain(m, change, mode).rules)
                self.assertEqual(m.state, state)
        with self.assertRaises(Unsupported):
            explain(m, {"delete": "items", "deletes": [{"q": {"_id": 111}, "limit": 1}]})
        for plan in contract.compile_plans("explain"):
            for i, step in enumerate(plan.steps):
                if "explain.write" in step.rules:
                    self.assertIn("explain.unchanged", plan.steps[i + 1].rules)
                    cursor = plan.steps[i + 1].expect.fields["cursor"].fields
                    with self.assertRaises(Violation):
                        check(cursor["firstBatch"], [], {})

    def test_c_collection_command_omits_inherited_read_concern(self):
        [plan] = [h for h in contract.compile_plans("explain") if h.name == "driver-explain"]
        for call in plan.steps[1:-1]:
            self.assertEqual(call.request["api"], "mongoc_collection_command_simple")
            self.assertIn("collectionReadConcern", call.request)
            [event] = call.expect.fields["events"]
            check(event["command"], call.request["command"], {})
            with self.assertRaises(Violation):
                check(event["command"], {**call.request["command"], "readConcern": {"level": "majority"}}, {})
