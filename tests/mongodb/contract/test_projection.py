import unittest

import contract
from mongo80 import projection, projection_cases as cases
from mongo80.terms import LastField, Unsupported, Violation, check


class ProjectionTests(unittest.TestCase):
    def project(self, spec, selector=None, index=0):
        return projection.apply([cases.documents()[index]], spec, selector or {}, set())[0]

    def test_position_is_selected_by_the_query_on_the_original_row(self):
        selector = {"points": {"$gt": 5}}
        self.assertEqual(self.project({"points.$": 1}, selector), {"_id": 1, "points": [7]})
        self.assertEqual(self.project({"games.$": 1}, selector),
                         {"_id": 1, "games": [{"score": 7, "team": 1}]})
        witness = next(cases.histories())
        result = witness.steps[1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([doc["points"] for doc in result], [[8], [7]])
        self.assertEqual(witness.steps[-2].expect.fields["cursor"].fields["nextBatch"],
                         [{"_id": 1, "games": [{"score": 7, "team": 1}]}])

    def test_element_predicate_order_omission_and_cardinality(self):
        spec = {"games": {"$elemMatch": cases.conditions()}, "rank": 1}
        pattern = self.project(spec, {"games.score": 8}, index=1)
        self.assertIsInstance(pattern, LastField)
        first = {"score": 7, "team": 1}
        check(pattern, {"rank": 2, "_id": 2, "games": [first]}, {})
        for wrong in ({"_id": 2, "games": [first], "rank": 2}, {"_id": 2, "rank": 2, "games": []},
                      {"_id": 2, "rank": 2, "games": [first, first]},
                      {"_id": 2, "rank": 2, "games": [{"score": 8, "team": 0}]}):
            with self.assertRaises(Violation):
                check(pattern, wrong, {})
        omitted = self.project(spec, index=2)
        self.assertEqual(omitted, {"_id": 3, "rank": 1})
        with self.assertRaises(Violation):
            check(omitted, {**omitted, "games": None}, {})

    def test_nested_slice_preserves_only_permitted_siblings(self):
        spec = {"details.points": {"$slice": [-2, 1]}}
        self.assertEqual(self.project({**spec, "rank": 1}),
                         {"_id": 1, "rank": 3, "details": {"points": [9]}})
        for extra in ({}, {"_id": 0}, {"rank": 0}):
            result = self.project({**extra, **spec})
            self.assertEqual(result["details"], {"points": [9], "color": "blue"})
            self.assertEqual(result["points"], [1, 7, 9, 6])
            self.assertFalse(set(result).intersection(extra))

    def test_offsets_clip_to_the_valid_interval(self):
        for arg, expected in ((-2, [9, 6]), (2, [1, 7]), (8, [1, 7, 9, 6]),
                              ([5, 2], []), ([-10, 2], [1, 7]), ([2, 3], [9, 6])):
            self.assertEqual(self.project({"points": {"$slice": arg}})["points"], expected)

    def test_image_projection_leaves_stored_document_intact(self):
        plan = next(h for h in cases.histories() if h.name == "projection-images")
        self.assertEqual(plan.steps[1].expect.fields["value"].fields["rank"], 3)
        self.assertEqual(plan.steps[2].expect.fields["value"], {"_id": 1, "rank": 5,
                                                               "details": {"points": [1, 7]}})
        rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(rows, [{**cases.documents()[0], "rank": 5}, cases.documents()[2]])

    def test_invalid_fields_are_rejected_before_the_mutation(self):
        histories = {h.name: h for h in cases.histories()}
        for key, spec in cases.invalid():
            rule = "projection." + key
            self.assertEqual(projection.violation(spec), rule)
            plan = histories["projection-" + key]
            for step in plan.steps[1:-1]:
                self.assertIn(rule, step.rules)
                self.assertEqual(step.expect.fields["ok"].value, 0)
            self.assertEqual(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"], cases.documents())

    def test_undefined_position_and_unknown_projections_are_outside_the_profile(self):
        m = cases.base("offline")
        for selector in ({"points": {"$gt": 1, "$lt": 8}}, {"points": 1, "games.score": 1}):
            with self.assertRaises(Unsupported):
                m.issue({"find": m.collection, "filter": selector, "sort": {"_id": 1},
                         "projection": {"points.$": 1}})
        self.assertEqual(len(m.steps), 1)
        with self.assertRaises(Unsupported):
            projection.apply([{"x": [1], "y": [2, 3]}], {"x.$": 1}, {"y": 3}, set())
        with self.assertRaises(Unsupported):
            self.project({"games": {"$other": 1}})

    def test_driver_forwards_exact_options_and_checks_rows(self):
        suite = contract.compile_plans("projection")
        self.assertCountEqual([h.name for h in suite], [h.name for h in [*cases.histories(), *cases.clients()]])
        call = next(s for s in suite[-1].steps if "client.more" in s.rules)
        self.assertIn("client.projection", call.rules)
        self.assertEqual(len(call.expect.fields["events"]), 2)
        self.assertEqual(call.expect.fields["rows"][-1], {"_id": 3, "rank": 1})
        event = call.expect.fields["events"][0]["command"]
        with self.assertRaises(Violation):
            check(event, {"find": "c_proj", "filter": {}, "sort": {"_id": 1}, "batchSize": 2}, {})
