import unittest

import contract
import operator_usage as usage
from mongo80.terms import Contains


class OperatorUsageTests(unittest.TestCase):
    def test_four_roles_for_max_and_three_for_slice(self):
        roles = usage.sources_by_role()
        self.assertEqual({r for r, s in roles if s == "$max"}, {"expression", "window", "group", "update"})
        self.assertEqual({r for r, s in roles if s == "$slice"}, {"expression", "projection", "update"})
        command = {"aggregate": "items", "pipeline": [
            {"$group": {"_id": "$x", "m": {"$max": {"$max": [1, "$y"]}}}},
            {"$setWindowFields": {"output": {"hi": {"$max": "$m"}}}},
            {"$project": {"cut": {"$slice": ["$a", 1]}}}]}
        found = set(usage.command("aggregate", Contains(command)))
        self.assertTrue({("expression", "$max"), ("window", "$max"), ("group", "$max"),
                         ("expression", "$slice")} <= found)
        self.assertNotIn(("update", "$max"), found)
        self.assertNotIn(("projection", "$slice"), found)

    def test_paths_modifiers_and_filters(self):
        statement = {"q": {"tags": {"$all": [{"$elemMatch": {"v": {"$ne": 2}}}]}},
                     "u": {"$max": {"a.$": 1, "b.$[]": 2, "c.$[x]": 3},
                           "$push": {"d": {"$each": [1], "$slice": 1, "$sort": -1}}},
                     "arrayFilters": [{"x": {"$gt": 0}}]}
        keys = set(usage.command("update", {"updates": [statement]}))
        self.assertEqual({k for role, k in keys if role == "update"},
                         {"$max", "$", "$[]", "$[<identifier>]", "$push", "$each", "$slice", "$sort"})
        self.assertEqual({k for role, k in keys if role == "query"}, {"$all", "$elemMatch", "$ne", "$gt"})
        self.assertNotIn(("pipeline", "$sort"), keys)
        find = {"projection": {"a.$": 1, "b": {"$slice": 2}, "c": {"$elemMatch": {"$gt": 2}}}}
        self.assertEqual(set(usage.command("find", find)),
                         {("projection", "$"), ("projection", "$slice"),
                          ("projection", "$elemMatch"), ("query", "$gt")})

    def test_document_values_and_literals_are_not_operators(self):
        literal = {"$max": {"$min": {"$count": 1}}}
        for name, body in (("insert", {"documents": [literal]}), ("explain", {"explain": literal}),
                           ("find", {"comment": literal, "sort": {"k": 1}})):
            self.assertEqual(list(usage.command(name, body)), [])
        self.assertEqual(set(usage.update({"$set": {"nested": literal}})), {("update", "$set")})
        self.assertEqual(set(usage.pipeline([{"$documents": [literal]}])), {("pipeline", "$documents")})
        self.assertEqual(set(usage.expression({"$literal": literal})), {("expression", "$literal")})
        self.assertEqual(set(usage.predicate({"d": {"$eq": literal}})), {("query", "$eq")})

    def test_nested_branches_and_bulk_update_pipelines(self):
        let = {"a": {"$sum": [1, 2]}}
        match = {"$match": {"$expr": {"$gt": ["$a", 1]}}}
        nested = [{"$lookup": {"pipeline": [{"$facet": {"data": [match]}}], "let": let}}]
        self.assertEqual(set(usage.pipeline(nested)), {("pipeline", "$lookup"), ("expression", "$sum"),
                         ("pipeline", "$facet"), ("pipeline", "$match"), ("query", "$expr"), ("expression", "$gt")})
        bulk = {"ops": [{"update": 0, "filter": {"a": {"$gt": 2}}, "updateMods": [{"$set": let}]}]}
        self.assertEqual(set(usage.command("bulkWrite", bulk)),
                         {("query", "$gt"), ("pipeline", "$set"), ("expression", "$sum")})

    def test_union_preserves_unmatched_reference_and_declaration(self):
        report = contract.coverage(details=True)
        rows = report["operatorUsage"]
        self.assertEqual(len(rows), report["inventory"]["operatorDeclarations"] +
                         len(report["inventory"]["referencesWithoutDeclaration"]))
        self.assertIsNone(rows["pipeline $vectorSearch"]["declaration"])
        self.assertFalse(rows["expression $vectorSearch"]["references"])
        self.assertGreater(rows["expression $vectorSearch"]["occurrences"]["error"], 0)
        self.assertFalse(rows["expression $vectorSearch"]["occurrences"]["ok"])
        self.assertGreater(rows["pipeline $vectorSearch"]["occurrences"]["error"], 0)
        self.assertGreater(rows["pipeline $vectorSearch"]["occurrences"]["ok"], 0)
        self.assertGreater(rows["group $max"]["citedOnStep"]["acc.max"], 0)
        plans = {plan.name: plan for plan in contract.compile_plans("all")}
        for label, row in rows.items():
            self.assertGreater(row["occurrences"]["requiredC"], 0, label)
            self.assertEqual(sum(row["occurrences"].values()), sum(row["profiles"].values()))
            self.assertEqual(set(row["occurrences"]), set(row["examples"]))
            for category, item in row["examples"].items():
                step = plans[item["history"]].steps[item["step"] - 1]
                self.assertTrue(any(c == category and name == item["command"] and
                                    tuple(label.split()) in set(usage.command(name, data))
                                    for name, data, c in usage.commands(step)), label)
