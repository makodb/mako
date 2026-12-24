"""Interior, crossing and invalid ring programs on a sphere."""

from .atomic_client import AtomicClient
from .geo_cases import index, point, ring, within
from .model import Model
from .path_cases import annotate
from .terms import Contains, Kind, Number, Step


ORDER = {"_id": 1}
ID = {"_id": 1}


def shape(kind, *parts):
    return {"type": kind, "coordinates": list(parts)}


def line(*points):
    return shape("LineString", *points)


def box(a, b, c, d):
    return shape("Polygon", ring(a, b, c, d))


def region(area, *, intersect=False):
    return {"place": {"$geoIntersects" if intersect else "$geoWithin": {"$geometry": area}}}


def both(*areas):
    return [region(area, intersect=flag) for area in areas for flag in (False, True)]


def areas():
    border = ring(-5, -4, 5, 4)
    plain = shape("Polygon", border)
    pierced = shape("Polygon", border, ring(-1, -1, 1, 1)[::-1])
    holes = shape("Polygon", border, ring(-3.4, -1.7, -2.1, 1.3), ring(2.3, -1.7, 3.4, 1.3))
    notch = shape("Polygon", [[-6, -6], [6, -6], [6, 6], [1.3, 6], [1.3, -1.4],
                              [-1.3, -1.4], [-1.3, 6], [-6, 6], [-6, -6]])
    parts = shape("MultiPolygon", [ring(-5.6, -4.5, -1.1, 4.5)], [ring(1.1, -4.5, 5.6, 4.5)])
    return plain, pierced, holes, notch, parts


def lines():
    return [line([-3.8, 0.3], [3.7, 0.3]), line([2, 2.5], [4.2, 2.6]),
            line([-8, 2.4], [8, 2.6]), line([-8, 8], [-6.5, 7]),
            line([-0.4, -0.5], [0.5, 0.6]), line([3.1, 3.2], [8, 8]),
            line([-2, 2.2], [-2, -2.4], [2, -2.4], [2, 2.2])]


def polygons():
    return [box(-2, -2, 2, 2), box(-0.4, -0.3, 0.4, 0.3), box(2.2, 1.7, 4, 3.2),
            box(4.4, 1.8, 7, 3.1), box(-8, -8, 8, 8), box(7, 7, 8, 8),
            shape("Polygon", ring(-3.9, -3.5, 3.9, 3.5), ring(-1.6, -1.6, 1.6, 1.6)[::-1]),
            box(-8, -0.2, 8, 0.2)]


def multi():
    return [shape("MultiPoint", [-4, 2.1], [4, 2.1]), shape("MultiPoint", [0, 0], [8, 2.2]),
            shape("MultiPoint", [-0.2, 0.1], [0.3, 0.4]),
            shape("MultiLineString", [[-4, 2.2], [-2.9, 2.3]], [[2.8, 2.2], [4.3, 2.4]]),
            shape("MultiLineString", [[-8, 3.1], [8, 3.2]], [[9, -7], [9, 8]]),
            shape("MultiPolygon", [ring(-4.3, 2, -2.2, 3)], [ring(2.2, 2, 4.3, 3)]),
            shape("MultiPolygon", [ring(-4.3, 2, -2.2, 3)], [ring(7, 7, 8, 8)])]


def collection(*parts):
    return {"type": "GeometryCollection", "geometries": list(parts)}


def cases():
    plain, pierced, holes, notch, parts = areas()
    shapes = both(plain, pierced, holes, notch, parts)
    cross = region(line([0.23, -7], [0.23, 7]), intersect=True)
    several = region(shape("MultiLineString", [[-9, 2.78], [9, 2.8]], [[0.31, -7], [0.31, 7]]),
                     intersect=True)
    probe = region(point(0.12, 0.06), intersect=True)
    probes = region(shape("MultiPoint", [-2.6, 2.6], [0.12, 0.06], [7.3, 7.3]), intersect=True)
    yield "line", lines(), [*shapes, cross, several], "geo.line"
    yield "surface", polygons(), [*shapes, cross, probe, probes, {"$and": [probe, probes]}], "geo.surface"
    yield "multi", multi(), [*shapes, cross, probes], "geo.multiple"
    collections = [collection(point(3, 3), lines()[1]), collection(point(9, 9), lines()[0]),
                   collection(polygons()[4], multi()[0]), collection(polygons()[5], lines()[3]),
                   collection(multi()[2], lines()[4], polygons()[1])]
    yield "collection", collections, [*shapes, cross], "geo.collection"
    caps = [within("$centerSphere", [[0, 0], radius]) for radius in (0.02, 0.08, 0.17)]
    yield "caps", lines() + polygons(), caps, "geo.cap_shapes"
    arc = [line([-30, 60], [30, 60]), line([-20, 59], [20, 59]),
           line([-1, 63], [1, 64]), point(0, 63), point(0, 60)]
    yield "latitude", arc, both(box(-2, 62.5, 2, 64.6), box(-2, 59.4, 2, 60.6)), "geo.geodesic"
    wrapped = [line([179, 0.5], [-179, 0.5]), line([175, 1.1], [-174, 1.1]), point(172, 0),
               box(178.7, -1, -178.7, 1), point(-179, 0), point(179, -1)]
    yield "wrapped", wrapped, both(box(177, -2, -177, 2), box(174, -3, 176, 3)), "geo.geodesic"


def rows(shapes):
    return [{"_id": i, "place": obj} for i, obj in enumerate(shapes)]


def pipeline(selector):
    return [{"$match": selector}, {"$sort": ORDER}, {"$project": ID}]


def program(name, documents, selectors, rule):
    m = Model("arcs_" + name, "records", "catalog_arcs_" + name)
    coll = m.collection
    m.issue({"insert": coll, "documents": rows(documents)})
    for indexed in (False, True):
        if indexed:
            m.issue(index(coll, "2dsphere"))
        for query in selectors:
            m.issue({"find": coll, "filter": query, "sort": ORDER, "projection": ID})
            if rule not in m.steps[-1].rules:
                annotate(m, rule)
            if indexed:
                m.issue({"aggregate": coll, "pipeline": pipeline(query), "cursor": {}})
                m.issue({"count": coll, "query": query})
    m.issue({"find": coll, "sort": ORDER})
    return m.finish()


def invalid():
    outside = ring(-4, -4, 4, 4)
    yield shape("Polygon", [[0, 0], [0, 4], [-3, 2], [1, 2], [0, 0]])
    yield shape("Polygon", outside, ring(3, 3, 5, 5))
    yield shape("Polygon", outside, ring(-2, -2, 1, 1), ring(0, 0, 2, 2))
    yield shape("Polygon", outside, ring(-2, -2, 2, 2), ring(-1, -1, 1, 1))
    yield shape("Polygon", ring(-1, -1, 1, 1), outside)


def rejected():
    m = Model("arcs_invalid", "records", "catalog_arcs_invalid")
    coll = m.collection
    m.issue({"insert": coll, "documents": rows([point(0, 0), point(7, 7)])})
    m.issue(index(coll, "2dsphere"))
    bad = Contains({"index": Number(0, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    write = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [bad]}, ("writeConcernError",))
    error = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    for i, obj in enumerate(invalid(), 2):
        row = {"_id": i, "place": obj}
        insert = {"insert": coll, "documents": [row], "$db": m.database}
        m.steps.append(Step(("wire.frame", "wire.body", "geo.invalid_ring"), insert, write))
        for query in both(obj):
            request = {"find": coll, "filter": query, "$db": m.database}
            m.steps.append(Step(("wire.frame", "wire.body", "geo.invalid_region"), request, error))
        m.issue({"find": coll, "sort": ORDER})
    m.issue({"find": coll, "filter": region(box(-4, -4, 4, 4)), "sort": ORDER})
    return m.finish()


def histories():
    for case in cases():
        yield program(*case)
    yield rejected()


def clients():
    for name, documents, selectors, _ in cases():
        c = AtomicClient("arcs_" + name)
        c.insert(rows(documents), many=True)
        for query in selectors:
            c.find(query, sort=ORDER, projection=ID)
        c.setup(index(c.collection, "2dsphere"))
        for query in selectors:
            c.find(query, sort=ORDER, projection=ID)
            c.aggregate(pipeline(query))
            c.count(query)
        c.find({}, sort=ORDER)
        yield c.finish()
