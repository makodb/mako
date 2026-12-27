"""Published shape examples and consistency of projection and mutation programs."""

import unittest
from copy import deepcopy

from mongo80 import project_cases as cases, projection, query, reshape
from mongo80.terms import Unsupported, Violation, check


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


def project(row, spec):
    return projection.apply([row], {"_id": 0, **spec}, {}, set())[0]


class NestedProjectionTest(unittest.TestCase):
    def test_projection_of_every_element_at_arbitrary_array_depth(self):
        row = {"a": [1, {}, {"b": 1}, {"b": 1, "c": 2}, [], [1, {"c": 1}]]}
        self.assertEqual(project(row, {"a.b": 1}), {"a": [{}, {"b": 1}, {"b": 1}, [], [{}]]})
        self.assertEqual(project(row, {"a": {"b": False}}),
                         {"a": [1, {}, {}, {"c": 2}, [], [1, {"c": 1}]]})
        self.assertEqual(project({"a": "text"}, {"a.b": 1}), {})
        self.assertEqual(project({}, {"a.b": 1}), {})
        self.assertEqual(project({}, {"a.b.c": "computed"}), {"a": {"b": {"c": "computed"}}})
        self.assertEqual(project({}, {"a.b.c": "$absent"}), {"a": {"b": {}}})

    def test_double_array_and_object_reconstruction(self):
        row = {"a": [[], [{"b": [[1, 2], {"c": 1, "d": 1}]}]]}
        self.assertEqual(project(row, {"a.b.c": "X"}),
                         {"a": [[], [{"b": [[{"c": "X"}, {"c": "X"}], {"c": "X"}]}]]})
        row = {"a": [1, {"b": 2}, 3, {}]}
        self.assertEqual(project(row, {"a.b": {"$literal": "$x"}}), {"a": [{"b": "$x"}] * 4})

    def test_numbers_are_only_object_keys(self):
        for source, expected in (({"2": 99}, {"2": 99}), ([0, 1, 2], []),
                                 ([0, 1, 2, 3, 4, {"obj": 123}, {"2": 123}], [{}, {"2": 123}])):
            self.assertEqual(project({"a": source}, {"a.2": 1}), {"a": expected})

    def test_set_and_unset_have_distinct_scalar_semantics_and_never_mutate_input(self):
        rows = cases.inputs()
        before = deepcopy(rows)
        out = reshape.transform(rows, "$set", {"a.b": "$tag", "tag": 1}, set(), {})
        b = {"b": 11}
        self.assertEqual(out[0], {"_id": 1, "tag": 1,
                                  "a": [b, b, b, {"b": 11, "c": 2}, [], [b, {"c": 1, "b": 11}]]})
        self.assertEqual(out[-1]["a"], {"b": 20})
        removed = reshape.transform(rows, "$unset", ["tag", "a.b"], set(), {})
        self.assertEqual(removed[0], {"_id": 1, "a": [1, {}, {}, {"c": 2}, [], [1, {"c": 1}]]})
        self.assertEqual(rows, before)
        self.assertEqual(removed[-1], {"_id": 10})

    def test_order_id_and_missing(self):
        row = {"b": 1, "_id": {"x": 3, "y": 2}, "a": 4}
        self.assertEqual(list(query.project([row], {"a": 1, "b": 1}, set())[0]), list(row))
        self.assertEqual(query.project([row], {"_id.x": 1}, set()), [{"_id": {"x": 3}}])
        self.assertEqual(query.project([row], {"_id.x": 0}, set()), [{**row, "_id": {"y": 2}}])
        self.assertEqual(project({"a": {"b": 1, "c": 2}}, {"a.b": 1, "a.c": "$$REMOVE"}),
                         {"a": {"b": 1}})

    def test_preflight_rejects_conflicts_with_and_without_matches(self):
        for plan in cases.histories():
            if "collision" in plan.name:
                kind = plan.name.removeprefix("project_collision_")
                code = 31249 if kind in {"prefix", "inner", "expression"} else 31250
                for step in plan.steps[1:-1]:
                    check(step.expect, {"ok": 0, "code": code, "errmsg": "path collision"}, {})
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 0, "code": 2, "errmsg": "bad value"}, {})
                self.assertEqual(batch(plan.steps[-1]), cases.inputs())
        for spec in ({"a": {"b.c": 1}}, {"a..b": 1}, {"a": {"x": 1, "y": 0}}, {"a.$x": 1}):
            with self.assertRaises(Unsupported):
                project({}, spec)

    def test_driver_reads_and_hinted_results(self):
        clients = list(cases.clients())
        plans = {h.name: h for h in cases.histories()}
        for client in clients[:-1]:
            raw = plans[client.name.removeprefix("driver-")]
            for request, call in zip(raw.steps[1:], client.steps[1:], strict=True):
                check(call.expect.fields["rows"], batch(request), {})
            self.assertEqual(batch(raw.steps[-1]), cases.inputs())
        hinted = [batch(s) for s in plans["project_hint"].steps[:-1] if s.command == "find"]
        self.assertEqual(hinted[:3], hinted[3:])
        written = batch(plans["project_update"].steps[-1])
        self.assertEqual(written[0]["a"], [{"b": 11}] * 4 + [[], [{"b": 11}, {"b": 11}]])
        check(clients[-1].steps[-1].expect.fields["rows"], written, {})
        images = plans["project_images"].steps
        self.assertEqual(images[1].expect.fields["value"]["tag"], 11)
        self.assertEqual(images[2].expect.fields["value"]["tag"], 1)
