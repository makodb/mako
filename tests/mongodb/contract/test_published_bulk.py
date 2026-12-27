from dataclasses import replace
import unittest

import contract
import published_bulk
import sources
from mongo80 import collection_bulk
from mongo80.terms import Unsupported, Violation, check


def execute(plan):
    return next(s for s in plan.steps if s.request["api"] == collection_bulk.PREFIX + "execute")


class PublishedCollectionBulks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("collection_batches")
        cls.plans = contract.compile_plans("published-bulk")
        cls.choice = next(p for p in cls.plans if p.name.endswith("arrayFilters_0"))

    def test_inputs_have_no_outputs_and_reconcile_with_pinned_audit(self):
        self.assertEqual(len(self.inputs), 16)
        index = {(r["suite"], r["testIndex"]): r["history"] for r in sources.rows("unified")
                 if "history" in r and r["suite"].startswith("crud/unified/bulkWrite-")}
        for entry, plan in zip(self.inputs, self.plans, strict=True):
            key = "crud/unified/" + entry["suite"] + ".json", entry["testIndex"]
            self.assertEqual(index[key], plan.name)
            with self.assertRaises(Unsupported):
                collection_bulk.programs({**entry, "outcome": {}})
            self.assertEqual(set(entry), {"suite", "testIndex", "documents", "arguments"})

    def test_unsorted_single_write_binds_summary_and_matching_final_data(self):
        obs = execute(self.choice).expect.fields
        stmt, = obs["events"][0]["command"].fields["updates"]
        self.assertEqual(stmt["q"], {})
        self.assertNotIn("sort", stmt)
        summary = obs["reply"]
        rows = self.choice.steps[-1].expect.fields["rows"]
        self.assertEqual([p.fields["nModified"] for p in summary.choices], [1, 0])
        self.assertEqual([p.fields["nMatched"] for p in summary.choices], [1, 1])
        for position, reply in enumerate(summary.choices):
            env = {}
            check(summary, reply.fields, env)
            with self.assertRaisesRegex(Violation, "inconsistent outcomes"):
                check(rows, rows.choices[1 - position], env)
            check(rows, rows.choices[position], env)
        with self.assertRaises(Violation):
            check(summary, {**summary.choices[0].fields, "nModified": 2}, {})

    def test_selection_cannot_be_detached_from_the_readback(self):
        step = self.choice.steps[-1]
        fields = step.expect.fields
        lost = replace(fields["rows"], agreement=None)
        new = replace(step, expect=replace(step.expect, fields={**fields, "rows": lost}))
        altered = replace(self.choice, steps=(*self.choice.steps[:-1], new))
        with self.assertRaisesRegex(ValueError, "collection bulk lifetime"):
            contract.validate([altered], contract.rulebook(), "client")

    def test_published_commands_cannot_rewrite_the_model(self):
        vector = next(r for r in self.inputs if r["suite"] == "bulkWrite-updateOne-sort")
        plan, = collection_bulk.programs(vector)
        initial = {"collectionName": "example", "databaseName": "test"}
        test = {"expectEvents": [{"events": [{"commandStartedEvent": {"command": {
            "update": "example", "updates": [{"sort": {"_id": 1}}]}}}]}]}
        with self.assertRaisesRegex(ValueError, "sort"):
            published_bulk.compare(vector, plan, initial, test)
        self.assertEqual(execute(plan).expect.fields["events"][0]["command"].fields["updates"][0]["sort"],
                         {"_id": -1})

    def test_update_pipeline_keeps_original_sort_and_array_shape(self):
        p = next(p for p in self.plans if p.name.endswith("updateOne-sort_0"))
        op = execute(p).expect.fields["events"][0]["command"].fields["updates"][0]
        self.assertEqual(op["sort"], {"_id": -1})
        self.assertIs(type(op["u"]), list)
        self.assertEqual(p.steps[-1].expect.fields["rows"][-1], {"_id": 3, "x": 1})

    def test_sorted_collection_bulk_observes_the_server_reply_separately(self):
        for vector in (r for r in self.inputs if r["suite"].endswith("-sort")):
            plan, = collection_bulk.programs(vector)
            step = execute(plan)
            self.assertTrue(step.request["observeWriteResult"])
            succeeded = step.expect.fields["succeeded"]
            reply = {"ok": 1, "n": 1, "nModified": 1}
            event = {"name": "update", "reply": reply}
            check(succeeded, [event], {})
            for wrong in ([], [event, event], [dict(event, name="insert")],
                          [dict(event, reply=dict(reply, n=0))], [dict(event, reply=dict(reply, nModified=0))]):
                with self.assertRaises(Violation):
                    check(succeeded, wrong, {})
            before = {"commandStartedEvent": {"command": {"update": "example"}}}
            after = {"commandSucceededEvent": {"commandName": "update", "reply": {"n": 1}}}
            initial = {"databaseName": "test", "collectionName": "example"}
            for events in ([after, before], [before], [before, after, after]):
                with self.assertRaisesRegex(ValueError, "callback order"):
                    published_bulk.compare(vector, plan, initial, {"expectEvents": [{"events": events}]})
