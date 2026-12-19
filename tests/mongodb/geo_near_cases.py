"""MongoDB 8.0 $geoNear stage parsing, indexed sources and result metadata."""
from bson import Decimal128, Int64
from pymongo.server_api import ServerApi

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from geo_indexes_cases import PLANE, SPHERE, create
from geo_predicates_cases import CORNER, INNER, ORIGIN, OUTER, RING, point, polygon
from near_find_cases import ANCHOR, CENTER, DISTANCE, LOCATION, META, PICK, documents, near

DB = "geo_near_stage"
GEO = "$geoNear"
BASE = {"near": ORIGIN, "distanceField": "d"}
GLOBE = {"near": ANCHOR, "distanceField": "d"}
MATCH = {"$match": {"tag": 1}}
LIMIT = {"$limit": 3}


def command(name, options, tail=(), prefix=(), batch=101, **kw):
    return {"aggregate": name, "pipeline": [*prefix, {GEO: options}, *tail], "cursor": {"batchSize": batch}, **kw}


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, kind, defs in [
        ("plain", PLANE, []),
        ("flat", PLANE, [("loc", PLANE)]),
        ("globe", SPHERE, [("loc", SPHERE)]),
        ("pair", PLANE, [("loc", SPHERE), ("other", PLANE)]),
        ("bothflat", PLANE, [("loc", PLANE), ("other", PLANE)]),
        ("bothglobe", SPHERE, [("loc", SPHERE), ("other", SPHERE)]),
    ]:
        docs = [{**d, "other": [d["_id"], 1]} for d in documents(kind == SPHERE)]
        yield f"seed-{name}", [], {"insert": name, "documents": docs}
        for i, (field, direction) in enumerate(defs):
            spec = create(name, key={field: direction})
            if i:
                spec["indexes"][0]["name"] = "second"
            yield f"index-{name}-{i}", [], spec
    for name, stages in [("view", [MATCH]), ("empty", [])]:
        yield f"view-{name}", [], {"create": name, "viewOn": "globe", "pipeline": stages}


def malformed():
    for i, value in enumerate([None, 0, "x", False, [], {}, {"near": ORIGIN}, {"distanceField": "d"}]):
        yield f"operand-{i}", value
    for name in ["near", "distanceField", "spherical", "includeLocs", "key", "query", "distanceMultiplier",
                 "maxDistance", "minDistance"]:
        for i, value in enumerate([None, 0, 1, -1, .5, Decimal128("1.25"), Int64(3), True, False, "", "x", "$x",
                                   "loc.x", "a..b", {}, [], INNER, [1, 2, 3], [1], {"$add": [2, 3]}]):
            yield f"field-{name}-{i}", {**BASE, name: value}
    for i, value in enumerate([point([0, 91]), [1, 180], {"x": 2, "y": 1}, point([1, 1, 2]),
                               polygon(RING), {"type": "LineString"}, {"type": "unknown"}, CENTER, "$loc", "$$missing"]):
        yield f"near-{i}", {**BASE, "near": value}
    for name in ["maxDistance", "minDistance", "distanceMultiplier"]:
        for i, value in enumerate([float("nan"), float("inf"), float("-inf"), {"$divide": [1, 0]}, "$tag"]):
            yield f"number-{name}-{i}", {**BASE, name: value}
    for name in ["foo", "num", "limit", "start", "uniqueDocs", "collation", "geoNear", "$maxDistance", "includeLoc"]:
        yield f"option-{name}", {**BASE, name: 1}
    for i, f in enumerate([near(), {"$bad": 2}, {"tag": {"$unknown": 1}}, {"$expr": {"$eq": ["$tag", 1]}}]):
        yield f"query-{i}", {**BASE, "query": f}


def transforms():
    for key, value in [
        ("query", {"tag": 1}), ("query", {"_id": {"$gte": 6}}), ("query", {"_id": 2}),
        ("includeLocs", "found"), ("distanceField", "calc.distance"), ("distanceField", "_id"),
        ("distanceField", "loc"), ("distanceField", "loc.inner.value"), ("distanceField", "tag.data"),
        ("distanceMultiplier", 0), ("distanceMultiplier", 2), ("distanceMultiplier", .001),
        ("distanceMultiplier", Decimal128("1.25")), ("maxDistance", 0), ("maxDistance", 200000),
        ("maxDistance", 2), ("minDistance", .02), ("minDistance", 300000), ("minDistance", 1),
        ("minDistance", {"$add": [1, 1]}), ("maxDistance", {"$literal": 2}),
    ]:
        yield {key: value}
    yield {"distanceField": "calc.d", "includeLocs": "calc.p"}
    yield {"distanceField": "d", "includeLocs": "d"}
    yield {"minDistance": 5, "maxDistance": 3}
    yield {"minDistance": 0, "maxDistance": 0}
    yield {"distanceField": "dist.value", "distanceMultiplier": .25, "query": {"tag": 1}, "key": "loc"}


def follow():
    for tail in [[], [LIMIT], [MATCH], [{"$skip": 1}, LIMIT], [{"$sort": {"_id": -1}}, LIMIT],
                 [{"$count": "n"}], [{"$project": PICK}], [{"$project": META}],
                 [{"$set": {"original": DISTANCE, "spot": LOCATION}}],
                 [{"$project": {"_id": 1, "d": 1}}, {"$project": {"where": LOCATION, "value": DISTANCE}}],
                 [{"$group": {"_id": "$tag", "n": {"$sum": 1}, "closest": {"$first": "$d"}}},
                  {"$sort": PICK}],
                 [{"$facet": {"top": [LIMIT], "rest": [{"$skip": 3}, {"$count": "n"}]}}]]:
        yield tail


def cases():
    for label, opts in malformed():
        yield label, command("flat", opts), []
    for name in ["missing", "plain", "flat", "globe", "pair", "bothflat", "bothglobe", "view", "empty", 1]:
        for i, opts in enumerate([BASE, GLOBE, {**BASE, "spherical": True}, {**GLOBE, "spherical": True}]):
            for j, key in enumerate([None, "loc", "other", "missing"]):
                yield f"source-{name}-{i}-{j}", command(name, opts if key is None else {**opts, "key": key}, [LIMIT]), []
    for name, start, opts in [("flat", "cartesian", BASE), ("flat", "radians", {**BASE, "spherical": True}),
                             ("globe", "spherical", {**BASE, "spherical": True}), ("globe", "meters", GLOBE)]:
        for i, more in enumerate(transforms()):
            yield f"{start}-opts-{i}", command(name, {**opts, **more}), []
        for i, extra in enumerate([{}, {"hint": "g"}, {"hint": "_id_"}, {"hint": "missing"}, {"hint": {"$natural": 1}},
                                   {"collation": {"locale": "simple"}}, {"allowDiskUse": False},
                                   {"apiVersion": "1", "apiStrict": True}]):
            yield f"{start}-command-{i}", command(name, opts, **extra), []
        for i, tail in enumerate(follow()):
            for j, batch in enumerate([0, 1, 101]):
                yield f"{start}-pipeline-{i}-{j}", command(name, {
                    **opts, "distanceMultiplier": 2, "includeLocs": "found",
                }, tail, batch=batch), []
        for i, prefix in enumerate([[MATCH], [LIMIT], [{"$skip": 0}], [{"$match": {}}], [{"$project": PICK}], [{GEO: opts}]]):
            yield f"{start}-preceding-{i}", command(name, opts, prefix=prefix), []
        for i, expr in enumerate(["$$pt", {"$literal": opts["near"]}, {"$const": opts["near"]}]):
            yield f"{start}-let-{i}", command(name, {**opts, "near": expr, "maxDistance": "$$dist"},
                                             let={"pt": opts["near"], "dist": {"$add": [1, 4]}}), []


def capture(address, client):
    return (capture_commands(address, client, DB, setup())
            + capture_pipeline(address, client, DB, [], cases()))


def geo_near_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        for options in [{}, {"server_api": ServerApi("1", strict=True)}]:
            with client(address, **options) as connection:
                places = connection[DB].globe
                pipeline = [
                    {GEO: {"near": "$$anchor", "distanceField": "result.km", "distanceMultiplier": .001,
                           "includeLocs": "result.location", "query": {"tag": 1}, "spherical": True}},
                    LIMIT, {"$project": {"result": 1, **META}},
                ]
                rows = list(places.aggregate(pipeline, let={"anchor": ANCHOR}, batchSize=1))
                assert [r["_id"] for r in rows] == [3, 5, 1]
                assert [r["where"] for r in rows] == [ORIGIN, [.2, 0], [1, 0]]
                assert all(r["result"] == {"km": r["d"] * .001, "location": r["where"]} for r in rows)
    return checks + 6
