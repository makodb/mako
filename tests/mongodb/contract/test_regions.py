import unittest
from math import radians

import contract
from mongo80 import geo, geo_cases as cases
from mongo80.model import Model
from mongo80.predicate import predicate
from mongo80.terms import Unsupported, Violation, check


def ids(query, data):
    match = predicate(query, set())
    return [d["_id"] for d in data if match(d)]


class RegionTests(unittest.TestCase):
    def test_flat_shapes_only_select_legacy_pairs(self):
        points = cases.grid() + [{"_id": 20, "place": cases.point(0, 0)}]
        for query, answer in zip(cases.plane_tests(), [[1, 2, 3], [1, 2, 3, 5], [1, 2, 3, 8]], strict=True):
            self.assertEqual(ids(query, points), answer)
        self.assertEqual(ids(cases.world_tests()[1], points), [1, 2, 3, 5, 20])
        reviews = contract.mandatory_reviews(contract.compile_plans("regions"), contract.rulebook())
        self.assertEqual(set(reviews), {"geo.exclude_box", "geo.exclude_center", "geo.exclude_polygon"})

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
