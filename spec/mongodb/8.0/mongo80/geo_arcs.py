"""Minor-arc GeoJSON predicates on a common open hemisphere.

A gnomonic projection maps great circles to straight lines and preserves
crossings. Only separated, nondegenerate examples receive a prediction.
"""

from dataclasses import dataclass
from itertools import combinations, pairwise
from math import cos, radians, sin

from . import geo
from .query import fields
from .terms import require


EPS = 1e-10
SHAPES = {"Point", "LineString", "Polygon"}
MULTI = {"Multi" + name: name for name in SHAPES}


def array(values, minimum=1):
    require(type(values) is list and len(values) >= minimum, "GeoJSON coordinate array")
    return values


def primitives(shape, *, child=False):
    """Yield component type and coordinates with longitude and latitude validated."""
    require(type(shape) is dict, "GeoJSON object")
    name = shape.get("type")
    if name == "GeometryCollection":
        require(not child, "single collection level")
        fields(shape, ["type", "geometries"])
        for part in array(shape["geometries"]):
            yield from primitives(part, child=True)
        return
    fields(shape, ["type", "coordinates"])
    require(type(name) is str and (name in SHAPES or name in MULTI), "GeoJSON geometry type")
    groups = array(shape["coordinates"]) if name in MULTI else [shape["coordinates"]]
    kind = MULTI.get(name, name)

    def line(raw, minimum):
        return tuple(geo.pair(p, True) for p in array(raw, minimum))

    for coords in groups:
        if kind == "Point":
            yield kind, geo.pair(coords, True)
        elif kind == "LineString":
            yield kind, line(coords, 2)
        else:
            yield kind, tuple(line(r, 4) for r in array(coords))


def vertices(parts):
    for name, data in parts:
        if name == "Point":
            yield data
        elif name == "LineString":
            yield from data
        else:
            for ring in data:
                yield from ring


def frame(center):
    """The two tangent components divided by depth in the center direction."""
    lng = radians(center[0])
    forward = geo.vector(center)
    east = (-sin(lng), cos(lng), 0)
    north = geo.cross(forward, east)

    def project(point, *, isolated=False):
        v = geo.vector(point)
        depth = geo.dot(v, forward)
        if isolated and depth <= 0:
            # An isolated point outside the query hemisphere cannot
            # lie on a minor edge or in the interior of this region.
            return None
        require(depth > 1e-3, "geometry outside the projection domain")
        return geo.dot(v, east) / depth, geo.dot(v, north) / depth

    return project


def side(a, b, p):
    return (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])


def separates(a, b, p):
    return any(x < min(u, v) - EPS or x > max(u, v) + EPS for u, v, x in zip(a, b, p, strict=True))


def sign(a, b, p):
    area = side(a, b, p)
    require(abs(area) > EPS or separates(a, b, p), "indeterminate boundary contact")
    return (area > 0) - (area < 0)


def crosses(first, second):
    a, b = first
    c, d = second
    u, v, x, y = sign(a, b, c), sign(a, b, d), sign(c, d, a), sign(c, d, b)
    return u * v < 0 and x * y < 0


def interior(ring, point):
    """Count crossings of the ray toward positive x. Count a shared vertex once."""
    parity = False
    for a, b in pairwise(ring):
        left = sign(a, b, point) > 0
        if (a[1] > point[1]) != (b[1] > point[1]) and left == (b[1] > a[1]):
            parity = not parity
    return parity


def simple_ring(ring):
    require(ring[0] == ring[-1] and len(set(ring[:-1])) == len(ring) - 1, "closed simple ring")
    edges = list(pairwise(ring))
    for i, (a, b) in enumerate(edges):
        require(abs(side(a, b, edges[i - 1][0])) > EPS, "nondegenerate ring vertex")
        for j in range(i + 2, len(edges)):
            if i or j != len(edges) - 1:
                require(not crosses((a, b), edges[j]), "self-intersecting polygon")


def disjoint(a, b):
    return not any(crosses(i, j) for i in pairwise(a) for j in pairwise(b))


def validate_rings(rings):
    for ring in rings:
        simple_ring(ring)
    exterior, *holes = rings
    for hole in holes:
        require(disjoint(exterior, hole) and interior(exterior, hole[0]), "hole inside exterior")
    for first, second in combinations(holes, 2):
        require(disjoint(first, second) and not interior(first, second[0]) and not interior(second, first[0]),
                "holes must be separate and unnested")


@dataclass(frozen=True)
class Piece:
    points: tuple
    edges: tuple = ()
    rings: tuple = ()

    def contains(self, point):
        if self.rings:
            return interior(self.rings[0], point) and not any(interior(h, point) for h in self.rings[1:])
        if self.edges:
            # No query depends on a point exactly on a line.
            for a, b in self.edges:
                sign(a, b, point)
            return False
        return self.points[0] == point

    def cuts(self, other):
        return any(crosses(i, j) for i in self.edges for j in other.edges)

    def overlaps(self, other):
        return (self.cuts(other) or any(self.contains(p) for p in other.points)
                or any(other.contains(p) for p in self.points))

    def covers(self, other):
        require(self.rings, "polygonal container")
        if self.cuts(other) or not all(self.contains(p) for p in other.points):
            return False
        # The other polygon could enclose an excluded island without
        # crossing any edge. Test a vertex of each excluded ring.
        return not other.rings or not any(other.contains(ring[0]) for ring in self.rings[1:])


def pieces(parts, project, *, stored=False):
    for kind, data in parts:
        if kind == "Point":
            point = project(data, isolated=stored)
            yield None if point is None else Piece((point,))
        elif kind == "LineString":
            points = tuple(map(project, data))
            require(all(a != b for a, b in pairwise(points)), "nonzero arc")
            yield Piece(points, tuple(pairwise(points)))
        else:
            rings = tuple(tuple(map(project, r)) for r in data)
            validate_rings(rings)
            yield Piece(tuple(v for r in rings for v in r[:-1]),
                        tuple(edge for r in rings for edge in pairwise(r)), rings)


def checked(shape):
    parts = list(primitives(shape))
    project = frame(next(vertices(parts)))
    result = list(pieces(parts, project))
    if shape["type"] == "MultiPolygon":
        require(not any(a.overlaps(b) for a, b in combinations(result, 2)), "disjoint polygon parts")
    return parts, project, result


def relation(name, shape, rules):
    within = name == "$geoWithin"
    _, project, regions = checked(shape)
    require(not within or shape["type"] in ("Polygon", "MultiPolygon"), "polygonal region")
    rules.add("geo.geometry")

    def match(value):
        if type(value) is list:
            value = {"type": "Point", "coordinates": value}
        stored = tuple(pieces(primitives(value), project, stored=True))
        if value["type"] != "Point" or shape["type"] not in ("Polygon", "MultiPolygon"):
            rules.add("geo.arcs")
        if within:
            return all(component is not None and any(area.covers(component) for area in regions)
                       for component in stored)
        return any(area.overlaps(component) for component in stored if component is not None for area in regions)

    return match
