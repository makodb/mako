"""Only the two published searches supply exact metadata scores."""

from copy import deepcopy
import unittest

from mongo80 import fulltext, stable_client, text_images as cases
from mongo80.terms import Unsupported, Violation, check, same_pattern


class TextImages(unittest.TestCase):
    def test_score_and_metadata_order(self):
        fixtures = [(4, 1.1, [None, 2, 2]), (3, 1.5, [None, 2, 2, 4, 4])]
        for plan, client, (winner, score, values) in zip(cases.histories(), stable_client.ordinary(cases.clients()),
                                                        fixtures, strict=True):
            seed, _ = plan.steps[:2]
            rows = deepcopy(seed.request["documents"])
            original = deepcopy(rows[winner - 1])
            self.assertEqual(len(plan.steps), 2 + 2 * len(values))
            self.assertEqual(len(client.steps), len(plan.steps))
            for i, version in enumerate(values):
                position = 2 + i * 2
                modify, read = plan.steps[position:position + 2]
                call, again = client.steps[position:position + 2]
                self.assertIn(cases.RULE, modify.rules)
                self.assertIn(cases.CLIENT, call.rules)
                self.assertEqual("sort" in modify.request, winner == 3)
                self.assertEqual("fields" in modify.request, winner == 4 or i >= 2)
                expected = dict(original)
                if version:
                    expected["addedField"] = version
                if "fields" in modify.request:
                    expected["score"] = score
                self.assertEqual(modify.expect.fields["value"], expected)
                self.assertTrue(same_pattern(modify.expect, call.expect.fields["reply"]))
                event, = call.expect.fields["events"]
                for name in ("query", "sort", "fields", "update", "remove", "new"):
                    self.assertEqual(event["command"].fields.get(name), modify.request.get(name))
                if i == len(values) - 1:
                    del rows[winner - 1]
                else:
                    rows[winner - 1]["addedField"] = i + 1
                self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], rows)
                self.assertEqual(again.expect.fields["rows"], rows)
                with self.assertRaises(Violation):
                    check(modify.expect.fields["value"], {**expected, "score": score + 0.1}, {})

    def test_unknown_scores_have_no_prediction(self):
        seed, index, modify = list(cases.histories())[1].steps[:3]
        data = {row["_id"]: dict(row) for row in seed.request["documents"]}
        catalog = {i["name"]: i for i in index.request["indexes"]}
        request = dict(modify.request)
        for change in ({"sort": {"_id": 1}}, {"query": {"$text": {"$search": "one"}}},
                       {"update": [{"$set": {"numbers": "four"}}]}):
            with self.assertRaises(Unsupported):
                fulltext.modification(data, catalog, {**request, **change}, set())
        with self.assertRaises(Unsupported):
            fulltext.modification(data, {}, request, set())
        data[3]["numbers"] = "two"
        with self.assertRaises(Unsupported):
            fulltext.modification(data, catalog, request, set())
