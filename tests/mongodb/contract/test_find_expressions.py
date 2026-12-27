"""Cover expression syntax in projection without confusing query or stage syntax."""

from copy import deepcopy
import unittest

import operator_usage
from mongo80 import find_expressions as cases, project_paths, stable_client
from mongo80.terms import Violation, check, same_pattern


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class ExpressionProjections(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = dict(zip((n for n, _ in cases.examples()), cases.histories(), strict=True))
        cls.clients = list(stable_client.ordinary(cases.clients()))

    def test_every_ordinary_expression_has_its_own_projection(self):
        roles = {k for role, k in operator_usage.sources_by_role() if role == "expression"}
        self.assertEqual(roles - self.plans.keys(), {"$meta", "$sampleRate", "$vectorSearch"})
        self.assertEqual(set(self.plans), project_paths.COMPUTED | {"$slice"})
        self.assertEqual(len(self.plans), 151)
        for (name, plan), client in zip(self.plans.items(), self.clients, strict=True):
            insert, find, read = plan.steps
            setup, call, end = client.steps
            self.assertEqual(client.name, "driver-" + plan.name)
            self.assertEqual(call.request["api"], "mongoc_collection_find_with_opts")
            self.assertIn(cases.CLIENT, call.rules)
            self.assertIn(cases.RULE, find.rules)
            self.assertIn("project.value", find.rules)
            actual = set(operator_usage.projection(find.request["projection"]))
            self.assertIn(("expression", name), actual)
            event, = call.expect.fields["events"]
            self.assertEqual(event["name"], "find")
            self.assertTrue(same_pattern(event["command"].fields["projection"], find.request["projection"]))
            self.assertTrue(same_pattern(rows(find), call.expect.fields["rows"]))
            self.assertTrue(same_pattern(rows(read), insert.request["documents"]))
            self.assertTrue(same_pattern(end.expect.fields["rows"], setup.request["documents"]))
            self.assertNotEqual(insert.request["insert"], setup.request["collection"])

    def test_slice_is_nested_and_hash_is_a_published_vector(self):
        step = self.plans["$slice"].steps[1]
        spec = step.request["projection"]
        self.assertEqual(spec["result"]["$let"]["in"], {"$slice": ["$x", 1, 1]})
        self.assertNotIn(("projection", "$slice"), set(operator_usage.projection(spec)))
        self.assertEqual(rows(step)[0]["result"], [2])
        key = rows(self.plans["$toHashedIndexKey"].steps[1])[0]["result"]
        self.assertEqual(key, -2938911267422831539)
        self.assertEqual(rows(self.plans["$literal"].steps[1])[0]["result"], "$a")

    def test_wrong_projected_value_and_report_of_mutation(self):
        insert, find, read = self.plans["$cmp"].steps
        with self.assertRaises(Violation):
            check(rows(find), [{"_id": 1, "result": 0}], {})
        changed = deepcopy(insert.request["documents"])
        changed[0]["result"] = -1
        with self.assertRaises(Violation):
            check(rows(read), changed, {})
