"""Field and registration checks for mixed collection validation errors."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import collection_validation as cv
from mongo80.terms import Violation, check


class CollectionValidation(unittest.TestCase):
    def test_merge_must_preserve_all_details_and_only_translate_index(self):
        item, merged = cv.error_pair(2, 1, 7)
        source = {"code": 121, "errmsg": "validation failed", "index": 1,
                  "errInfo": {"failingDocumentId": 7, "details": {"operatorName": "$type", "evidence": [1, 2]}}}
        env = {}
        check(item, source, env)
        output = dict(deepcopy(source), index=3)
        check(merged, output, env)
        for field, value in (("index", 1), ("errmsg", "different"), ("code", 2)):
            with self.assertRaises(Violation):
                check(merged, {**output, field: value}, env)
        output["errInfo"]["details"]["evidence"].pop()
        with self.assertRaises(Violation):
            check(merged, output, env)

    def test_ordered_prefix_and_unordered_continuation(self):
        ordered, unordered = cv.histories()
        for plan, indexes, ids in ((ordered, [3], [1, 2]), (unordered, [3, 4, 6], [1, 2, 3])):
            step, = [s for s in plan.steps if cv.CHECK in s.rules]
            fields = step.expect.fields
            self.assertTrue(step.request["observeServerReplies"])
            self.assertEqual([e["name"] for e in fields["events"]], ["insert", "update", "insert"][:len(ids)])
            self.assertEqual([e["name"] for e in fields["serverReplies"]], ["insert", "update", "insert"][:len(ids)])
            errors = fields["reply"].fields["writeErrors"]
            self.assertEqual([e.fields["index"] for e in errors], indexes)
            self.assertEqual([e["_id"] for e in plan.steps[-1].expect.fields["rows"]], ids)
            self.assertIn("127.0.0.1", driver.connection_string(27017, plan, None))
            incomplete = replace(plan, steps=plan.steps[:-1])
            with self.assertRaisesRegex(ValueError, "invalid insert validation"):
                contract.validate([incomplete], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "unregistered insert"):
                driver.connection_string(27017, incomplete, None)
