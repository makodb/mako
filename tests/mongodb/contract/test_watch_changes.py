from copy import deepcopy
import unittest

import contract
import published_watch_changes as published
import sources
from mongo80 import watch_changes as model
from mongo80.terms import Long, Unsupported
from published_watches import exact_children


class WatchChanges(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("watch_changes")}
        cls.cases = {k: model.compile_program(row) for k, row in cls.rows.items()}

    def test_container_type_controls_numeric_path_components(self):
        for doc, path, parts in (({"a": {"1": 1}}, "a.1", ["a", "1"]),
                                 ({"a": [{"1": 1}]}, "a.0.1", ["a", 0, "1"])):
            after, delta = model.assign(doc, {"$set": {path: 12}})
            self.assertEqual(delta["disambiguatedPaths"], {path: parts})
            self.assertEqual(delta["updatedFields"], {path: 12})
            self.assertNotEqual(doc, after)
        for doc, path in (({"1": 1}, "1"), ({"a": {"01": 1}}, "a.01"), ({"a": [1]}, "a.0")):
            self.assertNotIn("disambiguatedPaths", model.assign(doc, {"$set": {path: 2}})[1])
        for path in ("a.01", "a.1", "a.-1", "a.name"):
            with self.assertRaises(Unsupported):
                model.assign({"a": [1]}, {"$set": {path: 2}})

    def test_only_strict_prefix_uses_published_truncation_branch(self):
        seed = {"rows": [1, 2, 3], "extra": 1}
        after, delta = model.assign(seed, [{"$set": {"rows": [1, 2]}}])
        self.assertEqual(after, {"rows": [1, 2], "extra": 1})
        self.assertEqual(delta, {"updatedFields": {}, "removedFields": [],
                                 "truncatedArrays": [{"field": "rows", "newSize": 2}]})
        self.assertEqual(seed["rows"], [1, 2, 3])
        for value in ([1, 9], [1, 2, 3], [1, 2, 3, 4]):
            with self.assertRaises(Unsupported):
                model.assign(seed, [{"$set": {"rows": value}}])

    def test_published_index_requires_int32_and_exact_nested_description(self):
        expected = {"delta": {"parts": ["a", {"$$type": "int"}, "1"]}}
        good = {"delta": {"parts": ["a", 0, "1"]}, "extra": 1}
        published.asserted(expected, good)
        for bad in (Long(0), False, "0", 0.0, 2**31):
            with self.assertRaises(ValueError):
                published.asserted(expected, {"delta": {"parts": ["a", bad, "1"]}})
        good["delta"]["extra"] = 0
        with self.assertRaisesRegex(ValueError, "nested"):
            published.asserted(expected, good)
        exact_children({"stage": {"optional": {"$$exists": False}}}, {"stage": {}}, "watch")
        with self.assertRaisesRegex(ValueError, "nested"):
            exact_children({"stage": {"required": 1}}, {"stage": {}}, "watch")

    def test_order_identity_and_storage_are_independently_observable(self):
        plan, indices = self.cases["", 19]
        writes = [plan.steps[i] for i in indices[1:5]]
        self.assertEqual([s.request["clientSlot"] for s in writes], [1] * 4)
        events = [plan.steps[i].expect.fields["event"].fields for i in indices[5:]]
        self.assertEqual([event["operationType"] for event in events], ["insert", "update", "replace", "delete"])
        self.assertEqual(len({event["documentKey"]["_id"] for event in events}), 1)
        self.assertEqual(events[2]["fullDocument"]["x"], 3)
        self.assertEqual(plan.steps[-1].expect.fields["rows"].members, [])

    def test_expansion_omission_and_input_isolation(self):
        for i, stage in enumerate(({"showExpandedEvents": True}, {})):
            plan, indices = self.cases[model.EXPANDED, i]
            watch = plan.steps[indices[0]]
            self.assertEqual(watch.expect.fields["events"][0]["command"].fields["pipeline"],
                             [{"$changeStream": stage}])
            self.assertEqual("showExpandedEvents" in watch.request["opts"], i == 0)
        row = deepcopy(self.rows[model.PATHS, 0])
        row["steps"][-1]["expectResult"] = {}
        with self.assertRaises(Unsupported):
            model.compile_program(row)
