import unittest

import contract
import sources
from mongo80 import find_cases
from mongo80.terms import Long, Unsupported, Violation, check


def batches(name):
    plan = next(p for p in find_cases.histories() if p.name == "options_" + name)
    return [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps
            if s.command == "find" and "cursor" in s.expect.fields]


class ReadTests(unittest.TestCase):
    def test_open_and_closed_endpoints_and_independent_predicate(self):
        ordered = batches("boundaries")
        self.assertEqual([[d["_id"] for d in batch] for batch in ordered],
                         [[2, 3, 4, 5], [1, 2, 3], [3], [2, 3, 4], [1, 2, 3, 4, 5]])
        self.assertEqual(ordered[2], [{"_id": 3, "v": 30}])
        plan = next(p for p in find_cases.histories() if p.name == "options_boundaries")
        self.assertEqual([s.expect.fields["ok"].value for s in plan.steps[-4:]], [0, 0, 0, 1])

    def test_index_keys_and_collection_scan_cardinality(self):
        original, keys, empty, primary = batches("keys")
        self.assertEqual(len(original), 5)
        self.assertEqual(keys, [{"v": i} for i in (20, 30, 40)])
        self.assertEqual(empty, [{}] * 5)
        self.assertEqual(primary, [{"_id": i} for i in range(1, 6)])

    def test_duplicate_boundaries_and_reverse_scan_continue_over_batches(self):
        plan = next(p for p in find_cases.histories() if p.name == "options_paged")
        pages = [s.expect.fields["cursor"].fields for s in plan.steps if "cursor" in s.expect.fields]
        self.assertEqual([[d["_id"] for d in page.get("firstBatch", page.get("nextBatch"))]
                          for page in pages], [[2, 6], [3, 8], [4], [5, 4], [3]])

    def test_opaque_unique_record_identity_persists_across_order_changes(self):
        first, subset, disabled, plain = batches("records")
        self.assertEqual(disabled, plain)
        observed = [{**row, "$recordId": Long(100 - row["_id"])} for row in plain]
        env = {}
        for wrong in (99, Long(98)):
            with self.assertRaises(Violation):
                check(first, [{**observed[0], "$recordId": wrong}, *observed[1:]], env)
            self.assertFalse(env)
        check(first, observed, env)
        check(subset, observed[::-2], env)
        with self.assertRaises(Violation):
            check(subset, [{**observed[-1], "$recordId": Long(100)}, *observed[2::-2]], env)

    def test_unsupported_inputs_never_publish_model_state(self):
        m = find_cases.base("negative")
        for opts in ({"hint": {"v": True}}, {"hint": {"$natural": 1.0}}, {"maxTimeMS": 9},
                     {"allowDiskUse": 1}, {"hint": "by_v", "min": {"group": 1}},
                     {"hint": "by_v", "min": {"v": 2}, "max": {"v": 1}},
                     {"let": {"x": 1}, "filter": {"$expr": {"$eq": ["$v", "$$other"]}}}):
            with self.assertRaises(Unsupported):
                m.issue({"find": m.collection, "sort": {"_id": 1}, **opts})
        self.assertEqual(len(m.steps), 2)
        m.issue({"find": m.collection, "sort": {"_id": 1}, "showRecordId": True})
        with self.assertRaises(Unsupported):
            m.issue({"insert": m.collection, "documents": [{"_id": 6}]})

    def test_monitoring_distinguishes_omission_from_false(self):
        client = next(p for p in contract.compile_plans("reads") if p.name == "driver-opts")
        events = [s.expect.fields["events"][0]["command"] for s in client.steps if s.command == "find"]
        self.assertIn("allowDiskUse", events[2].absent)
        self.assertIs(events[3].fields["allowDiskUse"], False)
        self.assertIs(events[4].fields["allowDiskUse"], True)
        checked = [r["assertions"] for r in sources.rows("examples")
                   if r["suite"] in ("find-let", "find-allowdiskuse") and r["status"] == "checked"]
        self.assertEqual(checked.count(["startedFields", "operationStatus"]), 3)
        self.assertIn(["startedFields", "resultFields"], checked)
