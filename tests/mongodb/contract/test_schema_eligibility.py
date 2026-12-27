"""The source implications must leave the primary configuration checks intact."""

from collections import Counter
from dataclasses import replace
import unittest

import contract
from mongo80 import schema_types as cases, stable_client
from mongo80.terms import Binary, Long, Number, Violation, check


class SchemaEligibility(unittest.TestCase):
    def test_same_request_against_both_sources(self):
        raw = list(cases.histories(driver=False))
        clients = stable_client.ordinary(cases.histories(driver=True))
        self.assertEqual(len(raw), 121)
        seen = Counter()
        for plan, client in zip(raw, clients, strict=True):
            self.assertEqual(client.name, "driver-" + plan.name)
            mode = plan.name.removeprefix(cases.PREFIX).split("_")[0]
            self.assertEqual([i for i, s in enumerate(plan.steps) if s.review],
                             [i for i, s in enumerate(client.steps) if getattr(s, "review", None)])
            if not plan.steps[1].review:
                self.assertFalse(any(s.review for s in plan.steps))
                continue
            before, attempt, listing = plan.steps
            self.assertFalse(before.review)
            item, = attempt.request["encryptedFields"]["fields"]
            seen[mode, item["bsonType"]] += 1
            self.assertEqual(attempt.expect.fields["ok"], Number(1))
            self.assertEqual(attempt.review.expect.fields["ok"], Number(0))
            self.assertEqual(listing.review.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(listing.review.rule, attempt.review.rule + "_absent")
            for step, call in zip(plan.steps[1:], client.steps[1:], strict=True):
                self.assertTrue(contract.independent_review(call))
                self.assertEqual(call.review.rule, step.review.rule.replace("qe.", "client."))
                self.assertEqual(call.expect.fields["events"], call.review.expect.fields["events"])
            call = client.steps[1]
            self.assertFalse(contract.independent_review(replace(call, rules=("client.monitor",))))
            self.assertEqual(call.review.expect.fields["reply"].fields["code"].name,
                             call.review.expect.fields["error"].fields["code"].name)
        four = {"minKey", "maxKey", "null", "undefined"}
        self.assertEqual(seen, {**{("unindexed", k): 1 for k in four},
                                **{("equality", k): 2 for k in four | {"javascriptWithScope"}}})

    def test_unindexed_retains_one_type_and_no_query(self):
        for name in cases.NAMES:
            before, create, listing = cases.unindexed(name, driver=False).steps
            fields = create.request["encryptedFields"]
            item, = fields["fields"]
            self.assertEqual(item["bsonType"], name)
            self.assertNotIn("queries", item)
            self.assertEqual(before.request["filter"], listing.request["filter"])
            row = {"name": "records", "type": "collection", "info": {"uuid": Binary(bytes(range(16)), 4)},
                   "options": {"encryptedFields": {**fields}}}
            body = {"ok": 1, "cursor": {"id": Long(0), "ns": "example.$cmd.listCollections", "firstBatch": [row]}}
            check(listing.expect, body, {})
            if listing.review:
                with self.assertRaises(Violation):
                    check(listing.review.expect, body, {})
            for items in ([], [item, item], [{**item, "bsonType": "wrong"}], [{**item, "queries": {}}]):
                row["options"]["encryptedFields"]["fields"] = items
                with self.assertRaises(Violation):
                    check(listing.expect, body, {})
