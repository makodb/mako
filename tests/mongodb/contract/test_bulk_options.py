import unittest

import contract
import sources
from mongo80.bulk import Bulk
from mongo80.bulk_client import execute
from mongo80.fields import compatible
from mongo80.terms import Unsupported, Violation, check


class BulkOptions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p.steps for p in contract.compile_plans("bulk-options")}

    def test_validation_errors_stop_at_the_correct_original_index(self):
        _, first, bypass, last, read = self.cases["catalog_bulk_checks"]
        for step, inserted, errors in [(first, 1, 1), (bypass, 1, 0), (last, 0, 1)]:
            self.assertEqual(step.expect.fields["nInserted"], inserted)
            self.assertEqual(step.expect.fields["nErrors"], errors)
        trouble = first.expect.fields["cursor"].fields["firstBatch"].members[1]
        self.assertEqual((trouble.fields["idx"], trouble.fields["code"]), (1, 121))
        with self.assertRaises(Violation):
            check(trouble, {"idx": 0, "code": 121, "ok": 0, "n": 0, "errmsg": "invalid"}, {})
        self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"],
                         [{"_id": 1, "name": "one"}, {"_id": 2, "name": 2}])
        calls = [s.expect for s in self.cases["driver-bulk-validation"] if s.command == "bulkWrite"]
        self.assertEqual([c.fields["success"] for c in calls], [False, True, False])
        for call in (calls[0], calls[2]):
            self.assertIn("result", call.absent)
            self.assertEqual(call.fields["exception"]["writeErrors"]["0"]["code"], 121)

    def test_per_operation_selection_and_document_contents(self):
        end = self.cases["bulk_choices"][-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(end, [{"_id": 1, "array": [1, 9, 1], "word": "café", "selected": True},
                               {"_id": 2, "array": [2, 9, 1], "word": "cafe", "selected": True, "score": 2}])
        rows = self.cases["bulk_constants"][-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(rows, [{"_id": 1, "x": 21}, {"_id": 3, "x": 23}, {"_id": 4, "winner": True}])
        read = self.cases["driver-bulk-choices"][-1].expect.fields["rows"]
        self.assertEqual([r["values"] for r in read], [[1, 9, 1], [5, 2, 2]])
        self.assertEqual([r["_id"] for r in read if r.get("picked")], [2])

    def test_bulk_override_is_call_local(self):
        steps = self.cases["driver-bulk-concern"]
        self.assertEqual([s.expect.fields["events"][0]["command"].fields["writeConcern"]["w"]
                          for s in steps if s.command == "bulkWrite"], [1, "majority", 1])
        getters = [s for s in steps if s.request["api"] == "mongoc_client_get_write_concern"]
        self.assertEqual([s.expect.fields for s in getters], [{"w": 1, "events": []}] * 4)

    def test_published_options_and_sorted_reply_coverage(self):
        for example in sources.rows("examples"):
            if example["suite"].startswith("client-bulkWrite-"):
                self.assertEqual(example["status"], "checked")
                if example["suite"].endswith("-sort"):
                    self.assertEqual(example["assertions"],
                                     ["operationStatus", "startedFields", "replyFields", "finalDocuments"])
        rows = {r["path"]: r for r in contract.coverage(command="bulkWrite")["bulkWrite"]["fields"]}
        hint = rows["ops[].hint"]
        self.assertEqual((hint["typeLabel"], hint["typeRule"]), ("document", "bulk.hint"))
        self.assertTrue(compatible(hint["effectiveType"], "_id_"))
        self.assertFalse(compatible(hint["effectiveType"], 1))
        self.assertEqual(rows["comment"]["typeRule"], "bulk.comment")

    def test_incompatible_options_fail_before_publishing_model_state(self):
        m = Bulk("options", ("collection",))
        seed = {"insert": 0, "document": {"_id": 1}}
        update = {"update": 0, "filter": {}, "updateMods": {"$set": {"a": 1}}}
        for opts in ({"bypassDocumentValidation": 1}, {"maxTimeMS": 8}, {"let": {"x": "$a"}}):
            with self.assertRaises(Unsupported):
                m.issue([seed], **opts)
        for opts in ({"constants": {"x": 1}}, {"hint": {"_id": True}}, {"sort": {"_id": 1}, "multi": True}):
            with self.assertRaises(Unsupported):
                m.issue([seed, {**update, **opts}])
        self.assertFalse(m.states)
        self.assertFalse(m.steps)
        with self.assertRaises(Unsupported):
            execute({}, {"models": [{"replaceOne": {"namespace": "db.items", "filter": {},
                                                    "arrayFilters": [], "replacement": {"x": 1}}}]})
