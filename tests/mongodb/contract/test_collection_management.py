from dataclasses import replace
import unittest

import contract
import published_management
import sources
import unified
from mongo80 import collection_management as model, measurements, stable_client
from mongo80.terms import Violation, check


class CollectionManagementTests(unittest.TestCase):
    def test_nine_ordinary_cases_select_one_history_each(self):
        rows = [r for r in sources.rows("unified") if r["suite"].startswith("collection-management/")]
        self.assertEqual(len(rows), 9)
        plans = contract.compile_plans("collection-management")
        self.assertEqual(len(plans), 9)
        self.assertEqual({r["history"] for r in rows}, {p.name for p in plans})
        self.assertTrue(all(r["checked"] and r["gate"] == "candidate" for r in rows))
        deployed = {p.name: p.profile for p in plans}
        unified.validate_links(rows, deployed, {})
        self.assertEqual(list(deployed.values()).count(measurements.DRIVER), 1)
        historical, = (r for r in rows if deployed[r["history"]] == measurements.DRIVER)
        with self.assertRaisesRegex(ValueError, "invalid unified profile"):
            unified.validate_links([{**historical, "ordinary": ["replicaset"]}], deployed, {})

    def test_false_option_is_distinct_from_omission(self):
        for change in (True, False):
            plan = model.images(change)
            create = plan.steps[2]
            self.assertEqual(create.request["opts"], {model.CAPTURE: {"enabled": not change}})
            pattern = create.expect.fields["events"][0]["command"]
            self.assertEqual(pattern.fields[model.CAPTURE], create.request["opts"][model.CAPTURE])
            with self.assertRaises(Violation):
                check(pattern, {"create": create.request["collection"]}, {})
            self.assertEqual([s.command for s in plan.steps].count("collMod"), int(change))
            options = plan.steps[-1].expect.fields["rows"][0].fields["options"]
            check(options, {model.CAPTURE: {"enabled": True}}, {})
            for wrong in ({}, {model.CAPTURE: {"enabled": False}}):
                with self.assertRaises(Violation):
                    check(options, wrong, {})

    def test_duplicate_and_conversion_fail_differently(self):
        seed, _, ready, insert, convert, read = model.conflict().steps
        self.assertEqual(ready.request["api"], model.MODIFY)
        self.assertTrue(ready.expect.fields["success"])
        for call, code in ((insert, 11000), (convert, 359)):
            self.assertFalse(call.expect.fields["success"])
            check(call.expect.fields["error"], {"domain": "server", "code": code, "message": "conflict"}, {})
        self.assertEqual(read.expect.fields["rows"], seed.request["documents"])
        reply = convert.expect.fields["reply"]
        fields = {"ok": 0, "code": 359, "errmsg": "conflict"}
        check(reply, {**fields, "violations": [{"ids": [1, 2]}]}, {})
        for wrong in ({}, {"details": [{"ids": [1, 2]}]}, {"violations": [{"ids": [2, 1]}]},
                      {"violations": [{"ids": [1, 3]}]}, {"violations": [{"ids": [1, 2, 3]}]}):
            with self.assertRaises(Violation):
                check(reply, {**fields, **wrong}, {})

    def test_mutations_cannot_skip_the_failure_or_change_the_namespace(self):
        plan, = stable_client.ordinary([model.conflict()])
        issue = plan.steps[-2]
        for changed in (replace(issue, request={**issue.request, "database": "other"}),
                        replace(issue, expect=plan.steps[2].expect)):
            bad = replace(plan, steps=(*plan.steps[:-2], changed, plan.steps[-1]))
            with self.assertRaisesRegex(ValueError, "invalid collection management"):
                contract.validate([bad], contract.rulebook(), "client")

    def test_namespace_and_type_rebinding_preserve_the_published_filter(self):
        raw = {"listCollections": 1, "filter": {"name": {"$eq": "test"}}}
        remapped = published_management.remap(raw, "test", "c_private")
        self.assertEqual(remapped["filter"], {"name": {"$eq": "c_private"}})
        self.assertEqual(raw["filter"], {"name": {"$eq": "test"}})
