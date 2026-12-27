"""Proximity queries with integer planar distances and separated spherical distances."""

from .atomic_client import AtomicClient
from .geo_cases import index, point, rows
from .model import Model


def plane():
    return rows([(3, 4), (0, 0), (-8, 6), (0, 3), (7, 0), (0, -1), (5, 12)])


def earth():
    return rows([(2, 0), (-179, 0), (0, 0), (0, 4), (-1, 0), (178, 0), (0, -6)], True)


def near(center, name="$near", **options):
    bounds = {"$" + k: v for k, v in options.items()}
    if type(center) is dict:
        return {"place": {name: {"$geometry": center, **bounds}}}
    return {"place": {name: center, **bounds}}


def stage(location, **options):
    return {"$geoNear": {"near": location, "distanceField": "distance", **options}}


def prepare(name, spherical=True, indexed=True):
    m = Model("near_" + name, "points", "catalog_near_" + name)
    m.issue({"insert": m.collection, "documents": earth() if spherical else plane()})
    if indexed:
        m.issue(index(m.collection, "2dsphere" if spherical else "2d"))
    return m


def pipeline(m, *stages):
    m.issue({"aggregate": m.collection, "pipeline": list(stages), "cursor": {}})


def globe(reopen=False):
    m = prepare("earth_reopen" if reopen else "earth")
    c = m.collection
    if reopen:
        m.issue({"fsync": 1, "lock": False})
    handle = m.issue({"find": c, "filter": near(point(0, 0)), "batchSize": 2}, reopen_before=reopen)
    m.issue({"getMore": handle, "collection": c})
    for name in ("$near", "$nearSphere"):
        m.issue({"find": c, "filter": near(point(0, 0), name, minDistance=140000, maxDistance=500000)})
        m.issue({"find": c, "filter": near(point(179, 0), name, maxDistance=250000), "projection": {"place": 1}})
        m.issue({"find": c, "filter": near(point(0, 0), name, minDistance=0, maxDistance=900000),
                 "sort": {"_id": -1}, "skip": 1, "limit": 3})
    m.issue({"find": c, "filter": near([0, 0], "$nearSphere", minDistance=0.03, maxDistance=0.08)})
    m.issue({"find": c, "filter": {**near(point(0, 0)), "group": 1}, "limit": 2})
    pipeline(m, stage(point(0, 0), key="place", includeLocs="used", spherical=True,
                      distanceMultiplier=0.001, minDistance={"$add": [100000, 20000]},
                      maxDistance={"$multiply": [100000, 8]}))
    pipeline(m, stage(point(179, 0), maxDistance=500000, spherical=False))
    pipeline(m, stage([0, 0], spherical=True, distanceMultiplier=1000, query={"group": 1}),
             {"$skip": 1}, {"$limit": 2})
    return m.finish()


def recovery():
    return globe(True)


def flat():
    m = prepare("plane", False)
    c = m.collection
    m.issue({"find": c, "filter": near([0, 0])})
    m.issue({"find": c, "filter": near([0, 0]), "skip": 1, "limit": 3, "projection": {"group": 1}})
    m.issue({"find": c, "filter": near([0, 0], "$nearSphere", maxDistance=0.07)})
    pipeline(m, stage([0, 0], includeLocs="used", spherical=False, distanceMultiplier=2))
    pipeline(m, stage([0, 0], key="place", query={"group": 1}), {"$limit": 2})
    return m.finish()


def errors():
    origin = point(0, 0)
    line = {"type": "LineString", "coordinates": [[0, 0], [1, 1]]}
    for name, indexed, arg in (
            ("scan", False, near(origin)), ("scan_sphere", False, near(origin, "$nearSphere")),
            ("stage_scan", False, [stage(origin)]), ("line", True, near(line)),
            ("line_sphere", True, near(line, "$nearSphere")), ("stage_line", True, [stage(line)]),
            ("lower", True, near(origin, minDistance=-1)),
            ("upper", True, near(origin, "$nearSphere", maxDistance=-1)),
            ("nested", True, [stage(origin, query=near(origin))]),
            ("match", True, [{"$match": near(origin)}]),
            ("match_sphere", True, [{"$match": near(origin, "$nearSphere")}]),
            ("position", True, [{"$limit": 1}, stage(origin)]),
            ("distance", True, [{"$geoNear": {"near": origin, "spherical": True}}])):
        m = prepare("reject_" + name, indexed=indexed)
        if type(arg) is list:
            pipeline(m, *arg)
        else:
            m.issue({"find": m.collection, "filter": arg})
        m.issue({"find": m.collection, "sort": {"_id": 1}})
        yield m.finish()


def multiple():
    m = Model("near_two", "points", "catalog_near_two")
    c = m.collection
    data = [{**r, "second": point(r["_id"], 0)} for r in earth()]
    m.issue({"insert": c, "documents": data})
    m.issue(index(c, "2dsphere"))
    m.issue({"createIndexes": c, "indexes": [{"name": "other", "key": {"second": "2dsphere"}}]})
    pipeline(m, stage(point(0, 0)))
    for key in ("second", "place"):
        pipeline(m, stage(point(0, 0), key=key, includeLocs="used"), {"$limit": 3})
    return m.finish()


def histories():
    yield flat()
    yield globe()
    yield multiple()
    yield from errors()


def clients():
    for kind, data, origin in (("2d", plane(), [0, 0]), ("2dsphere", earth(), point(0, 0))):
        c = AtomicClient("near_" + kind)
        c.insert(data, many=True)
        c.setup(index(c.collection, kind))
        c.find(near(origin), batchSize=3)
        c.aggregate([stage(origin, key="place", includeLocs="used")], batchSize=2)
        if kind == "2dsphere":
            c.find(near(origin, "$nearSphere", minDistance=100000, maxDistance=500000),
                   sort={"_id": -1}, projection={"group": 1})
        yield c.finish()
