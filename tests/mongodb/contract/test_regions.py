import unittest
from math import radians

import contract
from mongo80 import geo, geo_cases as cases
from mongo80.model import Model
from mongo80.predicate import predicate
from mongo80.terms import Long, Unsupported, Violation, check


def ids(query, data):
    match = predicate(query, set())
    return [d["_id"] for d in data if match(d)]


class RegionTests(unittest.TestCase):
    def test_flat_shapes_project_stored_points_and_compare_the_manual_exclusion(self):
        points = cases.grid() + [{"_id": 20, "place": cases.point(0, 0)}, {"_id": 21, "place": cases.point(12, 12)}]
        for query, answer, h in zip(cases.plane_tests(), [[1, 2, 3], [1, 2, 3, 5], [1, 2, 3, 8]],
                                    list(cases.mixed())[:3], strict=True):
            self.assertEqual(ids(query, points), answer + [20])
            seed, step, _ = h.steps
            docs = seed.request["documents"]
            for i, predicate in enumerate((step.review.expect, step.expect)):
                for j, keys in enumerate((answer, answer + [9], answer + [9, 10])):
                    reply = {"ok": 1, "cursor": {"id": Long(0), "ns": "contract." + h.name,
                                                 "firstBatch": [d for d in docs if d["_id"] in keys]}}
                    if i == j:
                        check(predicate, reply, {})
                    else:
                        with self.assertRaises(Violation):
                            check(predicate, reply, {})
        self.assertEqual(ids(cases.world_tests()[1], points), [1, 2, 3, 5, 20])

    def test_malformed_region_operands_are_separate_from_point_storage(self):
        for step in cases.invalid_operand().steps[1:-1]:
            check(step.expect, {"ok": 0}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})

    def test_short_arc_crosses_antimeridian(self):
        self.assertAlmostEqual(geo.separation((179, 0), (-179, 0)), radians(2))
        self.assertAlmostEqual(geo.separation((0, 90), (150, 90)), 0)
        self.assertEqual(ids(cases.world_tests()[0], cases.world()), [8, 9])

    def test_exterior_hole_and_disjoint_parts(self):
        for query, answer in zip(cases.world_tests()[1:],
                                 [[1, 2, 3]] * 3 + [[3]] * 2 + [[1, 2, 3, 6]] * 2, strict=True):
            self.assertEqual(ids(query, cases.world()), answer)
        crossing = cases.ring(177, -2, -177, 2)
        for direction in (crossing, crossing[::-1]):
            self.assertEqual(ids(cases.area("Polygon", [direction]), cases.world()), [8, 9])

    def test_unsupported_geometry_and_edge_points_get_no_prediction(self):
        for invalid in (cases.within("$polygon", [[0, 0], [1, 1], [2, 2]]),
                        cases.area("Polygon", [[[0, 0], [1, 0], [0, 1]]]),
                        cases.area("Polygon", [cases.ring(-2, -2, 2, 2), cases.ring(3, 3, 4, 4)]),
                        cases.within("$centerSphere", [[0, 91], 0.1]),
                        cases.within("$center", [[0, 0], 5]),
                        cases.within("$box", [[0, 0], [10, 10]])):
            with self.assertRaises(Unsupported):
                ids(invalid, cases.grid())

    def test_bad_index_cannot_change_catalog(self):
        for kind, options in (("2d", {"bits": 0}), ("2d", {"bits": 33}),
                              ("2dsphere", {"coarsestIndexedLevel": 12, "finestIndexedLevel": 11})):
            m = Model("bad_grid", "grid", "catalog_bad_grid")
            m.issue({"create": m.collection})
            m.issue(cases.index(m.collection, kind, **options))
            self.assertEqual(list(m.state.catalog.indexes), ["_id_"])
            check(m.steps[-1].expect, {"ok": 0}, {})
            with self.assertRaises(Violation):
                check(m.steps[-1].expect, {"ok": 1}, {})

    def test_spherical_reopen_on_storage_path(self):
        history = cases.sphere(True)
        self.assertIn(history, contract.compile_plans("regions"))
        self.assertIn(history, contract.compile_plans("storage"))
