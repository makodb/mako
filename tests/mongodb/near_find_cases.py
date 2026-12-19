"""MongoDB 8.0 proximity query grammar, access paths and cursor behavior."""
from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from geo_indexes_cases import PLANE, SPHERE, create
from geo_predicates_cases import CORNER, INNER, ORIGIN, OUTER, RING, geo, point, polygon

DB = "geo_near_find"
NEAR, SPHERICAL = "$near", "$nearSphere"
GEOMETRY, MIN, MAX = "$geometry", "$minDistance", "$maxDistance"
ANCHOR = point(ORIGIN)
CENTER = {GEOMETRY: ANCHOR}
DISTANCE = {"$meta": "geoNearDistance"}
LOCATION = {"$meta": "geoNearPoint"}
META = {"_id": 1, "d": DISTANCE, "where": LOCATION}
DIRECTIONS = [NEAR, SPHERICAL]
PICK = {"_id": 1}
TYPES = [("absent", None), ("plain", None), ("flat", PLANE), ("globe", SPHERE)]


def documents(spherical=False):
    values = [OUTER, [1, 0], [-4, 0], ORIGIN, [179, 3], [.2, 0], INNER, CORNER, None, [], [-2, 5], [100, 89]]
    if spherical:
        values.extend([point([.25, -.5]), geo("MultiPoint", [[5, 5], [1, 2]]),
                       geo("LineString", [[0, 4], [1, 5]]),
                       polygon([[3, 7], [7, 9], [8, 13], [3, 7]])])
    return [{"_id": i, "loc": value, "tag": i % 2} for i, value in enumerate(values)] + [{"_id": 40}]


def near(op=NEAR, value=ORIGIN, *extra):
    return {"loc": {op: value, **dict(extra)}}


def valid(kind):
    yield NEAR, CENTER if kind == SPHERE else ORIGIN
    yield SPHERICAL, ORIGIN
    if kind == SPHERE:
        yield SPHERICAL, ANCHOR


def malformed():
    for value in [None, 0, True, "x", [], {}, [0], [1, "2"], [1, 2, "a"], [1, 2, -1],
                  [1, 2, 3, 4], [[1, 2]], {"x": 2, "y": 1}, [0, 91], [181, 0], [1, float("inf")],
                  [float("nan"), 2], [Decimal128("3"), Int64(1)], {"foo": 2}, {"foo": "bar"},
                  {MAX: 2}, {GEOMETRY: 1}, {GEOMETRY: {}}, {GEOMETRY: ORIGIN}, {GEOMETRY: {"x": 1, "y": 0}},
                  {GEOMETRY: point([0, 91])}, {GEOMETRY: point([0])}, {GEOMETRY: point([0, 1, 2])},
                  {GEOMETRY: point(["a", 0])}, {GEOMETRY: polygon(RING)}, {GEOMETRY: geo("LineString", [ORIGIN, OUTER])},
                  {GEOMETRY: {"type": "Place", "coordinates": [0, 1]}}, polygon(RING), point([1, 91]),
                  {"$bad": 1, **CENTER}, {**CENTER, "x": 1}, {**CENTER, "$other": 1}]:
        yield value


def parsing():
    for op in DIRECTIONS:
        for i, value in enumerate(malformed()):
            yield f"input-{op}-{i}", near(op, value)
        for i, value in enumerate([None, "2", True, {}, [], -1, 0, 1, 1.5, Decimal128("1.5"),
                                   Int64(3), float("nan"), float("inf"), float("-inf")]):
            for key in (MIN, MAX):
                yield f"outer-{op}-{key}-{i}", near(op, ORIGIN, (key, value))
                yield f"inner-{op}-{key}-{i}", near(op, {**CENTER, key: value})
        basic = near(op)
        for i, value in enumerate([
            {op: ORIGIN}, {"$or": [basic, {"tag": 1}]}, {"$nor": [basic]},
            {"$and": [basic, basic]}, {"$or": [basic]}, {"loc": {"$not": basic["loc"]}},
            {"arr": {"$elemMatch": basic}}, {"arr": {"$elemMatch": basic["loc"]}},
            {"loc": {"$gt": 1, op: ORIGIN}}, {"loc": {MAX: 2, op: ORIGIN}},
            {"loc": {op: ORIGIN, "$gt": 2}}, {"loc": {op: ORIGIN, "$uniqueDocs": True}},
            {"loc": {op: ORIGIN, "$foo": 1}}, near(op, CENTER, (MAX, 1)), near(op, ANCHOR, (MAX, 1)),
            near(op, ORIGIN, (MIN, 2), (MAX, 1)), near(op, {**CENTER, MIN: 2, MAX: 1}),
            near(op, [0, 0, 3], (MAX, 1)), {"loc": {op: {MAX: 1, **CENTER}}},
            {"loc": {op: ORIGIN}, "a": {op: ORIGIN}}, {"loc": {"$geoNear": ORIGIN}},
        ]):
            yield f"context-{op}-{i}", value


def operations(kind):
    for op in DIRECTIONS:
        for i, entry in enumerate([
            (ORIGIN,), (ANCHOR,), (CENTER,), ([0, 0, 1],),
            (ORIGIN, (MAX, 2)), (ORIGIN, (MIN, .04)), (ORIGIN, (MIN, .25), (MAX, 4)),
            ({**CENTER, MAX: 300000},), ({**CENTER, MIN: 300000},), ({**CENTER, MIN: 1, MAX: 200000},),
            ({**CENTER, MAX: 0},), ({"x": 0, "y": 0},), ([179, 2],), ([0, 90],),
        ]):
            yield f"form-{op}-{i}", near(op, *entry), {}
    for j, (op, value) in enumerate(valid(kind)):
        f = near(op, value)
        for i, filter_ in enumerate([f, {**f, "tag": 1}, {"$and": [f, {"_id": {"$gt": 2}}]},
                                    {"_id": 2, **f}, {"$and": [f, {"tag": {"$in": [1]}}]}]):
            yield f"residual-{j}-{i}", filter_, {"projection": PICK}
        for i, option in enumerate([
            {"sort": PICK}, {"sort": {"_id": -1}}, {"sort": {"$natural": 1}},
            {"batchSize": 0}, {"batchSize": 1}, {"batchSize": 2, "skip": 1}, {"limit": 2},
            {"singleBatch": True, "batchSize": 1}, {"batchSize": 2, "limit": 2},
            {"projection": META}, {"projection": {"d": DISTANCE}}, {"projection": {"where": LOCATION}},
            {"projection": {"tag": 1, "loc": 1, "d": DISTANCE}, "limit": 3},
            {"hint": "g"}, {"hint": {"loc": kind or SPHERE}}, {"hint": {"$natural": 1}},
            {"hint": "_id_"}, {"hint": "bad"}, {"hint": "g", "limit": 3, "projection": PICK},
            {"collation": {"locale": "simple"}}, {"apiVersion": "1", "apiStrict": True},
            {"apiVersion": "1", "apiStrict": True, "projection": META},
        ]):
            yield f"option-{j}-{i}", f, option


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, kind in TYPES[1:]:
        yield f"seed-{name}", [], {"insert": name, "documents": documents(kind == SPHERE)}
        if kind:
            yield f"index-{name}", [], create(name, kind)


def cases():
    for label, f in parsing():
        yield label, {"find": "plain", "filter": f}, []
    for name, kind in TYPES:
        for label, f, options in operations(kind):
            yield f"{name}-{label}", {"find": name, "filter": f, **options}, []
        for i, (op, val) in enumerate(valid(kind)):
            f = near(op, val)
            for j, first in enumerate([[], [{"$limit": 2}]]):
                yield f"match-{name}-{i}-{j}", {
                    "aggregate": name, "pipeline": [*first, {"$match": f}], "cursor": {},
                }, []


def capture(address, client):
    return (capture_commands(address, client, DB, setup())
            + capture_pipeline(address, client, DB, [], cases()))


def near_find_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
