"""Unit vectors, great-circle arcs, topology and catalog effects."""

import unittest

from mongo80 import geo_arcs as arcs, geo_arc_cases as cases
from mongo80.geo_cases import point, ring
from mongo80.predicate import predicate
from mongo80.terms import Unsupported


def matches(documents, selector):
    test = predicate(selector, set())
    return [row["_id"] for row in cases.rows(documents) if test(row)]


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class SphericalGeometry(unittest.TestCase):
    def test_crossing_and_containment_are_independent(self):
        plain, pierced, holes, notch, parts = cases.areas()
        lines = cases.lines()
        self.assertEqual(matches(lines, cases.region(plain)), [0, 1, 4, 6])
        self.assertEqual(matches(lines, cases.region(plain, intersect=True)), [0, 1, 2, 4, 5, 6])
        self.assertEqual(matches(lines, cases.region(pierced)), [1, 6])
        self.assertEqual(matches(lines, cases.region(holes)), [1, 4, 6])
        self.assertEqual(matches(lines, cases.region(notch)), [1, 6])
        self.assertEqual(matches(lines, cases.region(parts)), [1])
        self.assertEqual(matches(lines, cases.region(cases.line([0.23, -7], [0.23, 7]), intersect=True)),
                         [0, 2, 4, 6])

    def test_covering_a_hole_is_not_containment(self):
        _, pierced, _, _, _ = cases.areas()
        stored = cases.polygons()
        # Both 0 and 6 surround the hole. Only 6 excludes its interior.
        self.assertEqual(matches(stored, cases.region(pierced)), [2, 6])
        self.assertEqual(matches(stored, cases.region(pierced, intersect=True)), [0, 2, 3, 4, 6, 7])
        self.assertEqual(matches(stored, cases.region(point(0.12, 0.06), intersect=True)), [0, 1, 4, 7])

    def test_two_components_can_lie_in_separate_regions(self):
        parts = cases.areas()[-1]
        self.assertEqual(matches(cases.multi(), cases.region(parts)), [0, 3, 5])
        self.assertEqual(matches(cases.multi(), cases.region(parts, intersect=True)), [0, 3, 4, 5, 6])

    def test_short_arc_curvature_and_antimeridian(self):
        by_name = {name: [matches(rows, q) for q in queries] for name, rows, queries, _ in cases.cases()
                   if name in ("latitude", "wrapped")}
        self.assertEqual(by_name["latitude"], [[2, 3], [0, 2, 3], [4], [1, 4]])
        self.assertEqual(by_name["wrapped"], [[0, 3, 4, 5], [0, 1, 3, 4, 5], [], [1]])

    def test_invalid_rings_and_unsupported_boundaries(self):
        for obj in cases.invalid():
            with self.assertRaises(Unsupported):
                arcs.checked(obj)
        for obj in (cases.line([0, 0], [0, 0]), cases.line([-90, 0], [90, 0]),
                    cases.collection(cases.collection(point(0, 0))),
                    cases.shape("MultiPolygon", [ring(0, 0, 2, 2)], [ring(1, 1, 3, 3)])):
            with self.assertRaises(Unsupported):
                arcs.checked(obj)
        with self.assertRaisesRegex(Unsupported, "boundary"):
            matches([point(0, 0)], cases.region(cases.box(0, -1, 1, 1)))

    def test_each_indexed_read_matches_a_scan_a_count_and_an_aggregation(self):
        for data in cases.cases():
            p = cases.program(*data)
            n = len(data[2])
            self.assertEqual(p.steps[1 + n].command, "createIndexes")
            for i in range(n):
                first = p.steps[i + 1]
                start = 2 + n + 3 * i
                later, aggregate, count = p.steps[start:start + 3]
                self.assertEqual(batch(first), batch(later))
                self.assertEqual(batch(first), batch(aggregate))
                self.assertEqual(len(batch(first)), count.expect.fields["n"].value)
            self.assertEqual(p.steps[0].request["documents"], batch(p.steps[-1]))

    def test_invalid_writes_leave_both_valid_rows_visible(self):
        p = cases.rejected()
        for i in range(2, len(p.steps) - 1, 4):
            write, within, intersect, read = p.steps[i:i + 4]
            self.assertEqual(write.expect.fields["n"].value, 0)
            self.assertEqual(within.expect.fields["ok"].value, 0)
            self.assertEqual(intersect.expect.fields["ok"].value, 0)
            self.assertEqual(batch(read), p.steps[0].request["documents"])
        self.assertEqual([r["_id"] for r in batch(p.steps[-1])], [0])
