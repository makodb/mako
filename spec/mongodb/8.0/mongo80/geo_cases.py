"""Bounded planar and spherical membership before and after index creation."""

from dataclasses import replace

from .atomic_client import AtomicClient
from .model import Model
from .terms import SourceReview, Step, fail


def point(x, y):
    return {"type": "Point", "coordinates": [x, y]}


def rows(points, sphere=False):
    return [{"_id": i, "place": point(x, y) if sphere else [x, y], "group": i % 2}
            for i, (x, y) in enumerate(points, 1)]


def grid():
    return rows([(0, 0), (1, 1), (3, 4), (6, 4), (-5, 0), (7, 7), (9, 0), (0, 6)])


def world():
    data = rows([(0, 0), (1, 1), (4, 4), (8, 2), (-7, 5), (12, 1), (-10, 30),
                 (179, 1), (-179, -1), (-175, 4)], True)
    return data + [{"_id": 11}, {"_id": 12, "place": None}, {"_id": 13, "place": []}]


def within(name, arg):
    return {"place": {"$geoWithin": {name: arg}}}


def area(kind, rings, intersects=False):
    geometry = {"$geometry": {"type": kind, "coordinates": rings}}
    return {"place": {"$geoIntersects" if intersects else "$geoWithin": geometry}}


def plane_tests():
    return [within("$box", [[-3, -3], [5, 5]]), within("$center", [[0, 0], 5.5]),
            within("$polygon", [[-2, -2], [10, -2], [-2, 10]])]


def ring(a, b, c, d):
    return [[a, b], [c, b], [c, d], [a, d], [a, b]]


def world_tests():
    outer, inner = ring(-6, -6, 6, 6), ring(-2, -2, 2, 2)[::-1]
    parts = [[outer], [ring(10, -2, 14, 3)]]
    return [within("$centerSphere", [[179.5, 0], 0.06]),
            within("$centerSphere", [[0, 0], 0.1]),
            *(area(kind, rings, intersects) for kind, rings in
              (("Polygon", [outer]), ("Polygon", [outer, inner]), ("MultiPolygon", parts))
              for intersects in (False, True))]


def index(c, kind, **opts):
    return {"createIndexes": c, "indexes": [{"name": "locations", "key": {"place": kind}, **opts}]}


def region_search(kind, data, tests, options, reopen=False):
    name = "geo_" + kind + ("_reopen" if reopen else "")
    m = Model(name, "points", "catalog_" + name)
    c = m.collection
    m.issue({"insert": c, "documents": data})
    for query in tests:
        m.issue({"find": c, "filter": query, "sort": {"_id": 1}})
    m.issue(index(c, kind, **options))
    if reopen:
        m.issue({"fsync": 1, "lock": False})
    for n, query in enumerate(tests):
        m.issue({"find": c, "filter": query, "sort": {"_id": 1}}, reopen_before=reopen and n == 0)
    m.issue({"listIndexes": c})
    m.issue({"aggregate": c, "pipeline": [{"$match": tests[0]}, {"$sort": {"_id": -1}}], "cursor": {}})
    m.issue({"count": c, "query": tests[1]})
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def sphere(reopen=False):
    options = {"2dsphereIndexVersion": 3, "coarsestIndexedLevel": 5, "finestIndexedLevel": 20}
    return region_search("2dsphere", world(), world_tests(), options, reopen)


def mixed():
    for query in (*plane_tests(), within("$centerSphere", [[0, 0], 0.1])):
        shape = next(iter(query["place"]["$geoWithin"]))[1:]
        name = "geo_mixed_" + shape
        m = Model(name, name)
        extra = [{"_id": 9, "place": point(0, 0)}, {"_id": 10, "place": point(12, 12)}]
        m.issue({"insert": name, "documents": grid() + extra})
        find = {"find": name, "filter": query, "sort": {"_id": 1}}
        m.issue(find)
        if shape != "centerSphere":
            # The exclusion reading uses the identical predicate and
            # namespace, evaluated solely over the legacy locations.
            legacy = Model(name, name)
            legacy.issue({"insert": name, "documents": grid()})
            legacy.issue(find)
            review = SourceReview("geo.exclude_" + shape, legacy.steps[-1].expect)
            m.steps[-1] = replace(m.steps[-1], review=review)
        m.issue({"find": name, "sort": {"_id": 1}})
        yield m.finish()


def invalid_operand():
    name = "geo_region_syntax"
    corners = ring(-5, -5, 5, 5)
    polygon = {"type": "Polygon", "coordinates": [corners]}
    m = Model(name, name)
    m.issue({"insert": name, "documents": rows([(0, 0), (12, 12)], True)})
    for key, shape in (("$polygon", polygon), ("$geometry", corners), ("$geometry", [[-5, -5], [5, 5]])):
        request = {"find": name, "filter": within(key, shape), "$db": m.database}
        m.steps.append(Step(("wire.frame", "wire.body", "geo.region_syntax"), request, fail()))
    m.issue({"find": name, "filter": within("$geometry", polygon), "sort": {"_id": 1}})
    return m.finish()


def histories():
    yield region_search("2d", grid(), plane_tests(), {"bits": 24, "min": -100, "max": 100})
    yield sphere()
    yield from mixed()
    yield invalid_operand()
    for lower, upper in ((0, 30), (5, 5)):
        name = f"geo_levels_{lower}_{upper}"
        m = Model(name, "points", "catalog_" + name)
        m.issue({"insert": m.collection, "documents": world()})
        m.issue(index(m.collection, "2dsphere", coarsestIndexedLevel=lower, finestIndexedLevel=upper))
        m.issue({"listIndexes": m.collection})
        m.issue({"find": m.collection, "filter": world_tests()[0], "sort": {"_id": 1}})
        yield m.finish()
    for kind, cases in (("2d", [{"bits": 0}, {"bits": 33}]),
                        ("2dsphere", [{"coarsestIndexedLevel": a, "finestIndexedLevel": b}
                                      for a, b in ((-1, 15), (12, 31), (22, 6))])):
        name = "geo_options_" + kind
        m = Model(name, "items", "catalog_" + name)
        m.issue({"create": m.collection})
        for opts in cases:
            m.issue(index(m.collection, kind, **opts))
            m.issue({"listIndexes": m.collection})
        yield m.finish()


def clients():
    for kind, data, tests in (("2d", grid(), plane_tests()), ("2dsphere", world(), world_tests())):
        c = AtomicClient("geo_region_" + kind)
        c.insert(data, many=True)
        c.setup(index(c.collection, kind))
        for query in tests:
            c.find(query, sort={"_id": 1})
        c.aggregate([{"$match": tests[1]}, {"$sort": {"_id": 1}}])
        c.count(tests[0])
        yield c.finish()
