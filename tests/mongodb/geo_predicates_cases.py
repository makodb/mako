"""Planar and spherical predicates, shared across command and pipeline matchers."""
from math import pi

from bson import Decimal128, Int64
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline

DB = "geo_predicates_probe"
WITHIN, INTERSECT = "$geoWithin", "$geoIntersects"
ORIGIN, INNER, CORNER, OUTER = [0, 0], [1, 1], [2, 2], [3, 3]
RING = [ORIGIN, [2, 0], CORNER, [0, 2], ORIGIN]
HOLE = [[.5, .5], [.5, 1.5], [1.5, 1.5], [1.5, .5], [.5, .5]]
WEST = [[-4, -3], [-3, -3], [-3, -2], [-4, -2], [-4, -3]]
DATE_LINE = [[175, -5], [-175, -5], [-175, 5], [175, 5], [175, -5]]
STRICT = "urn:x-mongodb:crs:strictwinding:EPSG:4326"
BOX = {"$box": [ORIGIN, CORNER]}
CIRCLE = {"$center": [ORIGIN, 2]}
SPHERE = {"$centerSphere": [ORIGIN, .035]}
LINE = [INNER, OUTER]
CROSS = [[-1, 1], [3, 1]]


def geo(kind, coordinates, **fields):
    return {"type": kind, "coordinates": coordinates, **fields}


def point(coords):
    return geo("Point", coords)


def polygon(*rings, **fields):
    return geo("Polygon", list(rings), **fields)


def collection(*geometries):
    return {"type": "GeometryCollection", "geometries": list(geometries)}


def crs(name):
    return {"type": "name", "properties": {"name": name}}


def geometry(value):
    return {"$geometry": value}


AREA = geometry(polygon(RING))
PLACE = geometry(point(INNER))


def stored_values():
    return [
        ORIGIN, INNER, CORNER, OUTER, [0, 1], [1, 0], [1, 2], [2, 1], [.5, 1],
        [1, 2.0001], [2, 0], [0, 2], [-1, -1], [-3.5, -2.5], [-179, 0],
        [179, 1], [180, 0], [-180, 0], [0, 90], [1, 89], [181, 0], [0, -91], [999, 999],
        [1, 1, "altitude"], {"lon": 1, "lat": 1}, {"x": 1, "y": 2, "z": None},
        [Int64(1), Decimal128("1.25")], {"x": 1, "y": 2, **point(OUTER)},
        [INNER, OUTER], [OUTER, INNER], [point(INNER), point(OUTER)], [OUTER, [INNER]],
        point(INNER), point(OUTER), point([1, 1, 123]), point([1, 1, "height"]),
        point({"lng": 1, "lat": 1}), point([198, 5]), point([1]), point("bad"),
        geo("MultiPoint", [ORIGIN, INNER]), geo("MultiPoint", LINE), geo("MultiPoint", []),
        geo("LineString", [ORIGIN, INNER]), geo("LineString", LINE), geo("LineString", CROSS),
        geo("LineString", RING), geo("LineString", [ORIGIN, [2, 0]]), geo("LineString", [INNER]),
        geo("MultiLineString", [LINE, CROSS]), geo("MultiLineString", [HOLE]),
        polygon(RING), polygon(HOLE), polygon(RING, HOLE), polygon(WEST), polygon(DATE_LINE),
        geo("MultiPolygon", [[RING], [WEST]]), collection(point(ORIGIN)),
        collection(point(INNER), point(OUTER)), collection(point(INNER), polygon(HOLE)),
        collection(polygon(WEST), geo("LineString", CROSS)), collection(), collection(collection(point(INNER))),
        {"a": INNER}, {"coordinates": INNER}, {"type": "Unknown"}, [None, 0], [1, "1"], [1],
        {"latitude": 2}, [], {}, "1, 1", 1, None,
        *[geo("LineString", line) for line in [HOLE, HOLE[::-1], HOLE[:2], HOLE[1::-1], [ORIGIN, HOLE[0]],
                                             [HOLE[0], ORIGIN], [HOLE[0], INNER]]],
        *[[x, 0] for x in [1e-12, 1e-8, 6e-8, 8e-8, -1e-12, -1e-8, -6e-8]],
        [float("nan"), 0], [0, float("inf")], point([0, float("-inf")]),
    ]


VALUES = stored_values()
SETUP = [
    {"dropDatabase": 1},
    {"insert": "c", "documents": [{"_id": i, "x": val} for i, val in enumerate(VALUES)] + [
        {"_id": 101, "a": [{"b": INNER}, {"b": OUTER}]},
        {"_id": 102, "a": [{"b": point(OUTER)}, {"b": point(INNER)}]},
        {"_id": 103},
    ]},
    {"create": "v", "viewOn": "c", "pipeline": [{"$project": {"x": 1}}]},
]


def find(query, source="c", batch=101, **options):
    return {"find": source, "filter": query, "projection": {"_id": 1},
            "sort": {"_id": 1}, "batchSize": batch, **options}


def shapes():
    for shape in [
        BOX, {"$box": [CORNER, ORIGIN]}, {"$box": [INNER, INNER]}, {"$box": [[0, 2], [2, 0]]},
        {"$box": [[170, -90], [-170, 90]]}, {"$box": [[-500, -500], [500, 500]]},
        {"$box": [{"a": 0, "b": 0}, {"x": 2, "y": 2}]}, CIRCLE,
        {"$center": [INNER, 0]}, {"$center": [ORIGIN, 2**.5]}, {"$center": [OUTER, Decimal128("2")]},
        {"$polygon": RING}, {"$polygon": RING[:-1]}, {"$polygon": RING[::-1]},
        {"$polygon": [ORIGIN, [2, 0], [0, 2]]}, {"$polygon": [ORIGIN, CORNER, [0, 2], [2, 0]]},
        SPHERE, {"$centerSphere": [ORIGIN, 0]}, {"$centerSphere": [[180, 0], .1]},
        {"$centerSphere": [[0, 90], .02]}, {"$centerSphere": [ORIGIN, pi]},
        {"$centerSphere": [ORIGIN, pi * 2]},
    ]:
        yield shape
    for ring in [RING, HOLE, RING[::-1], HOLE[::-1]]:
        for segment in [ring, ring[:2], [ring[0], OUTER], [ring[0], INNER]]:
            yield geometry(geo("LineString", segment))
    for obj in [
        INNER, {"x": 1, "y": 1}, point(INNER), point(ORIGIN), point([180, 0]),
        point([1, 0]), point([1, 2]), point([-3, -3]),
        geo("MultiPoint", [INNER, OUTER]), geo("MultiPoint", [ORIGIN, CORNER]),
        geo("LineString", [ORIGIN, CORNER]), geo("LineString", CROSS),
        geo("LineString", LINE), geo("LineString", [ORIGIN, [2, 0]]),
        geo("MultiLineString", [LINE, CROSS]), polygon(RING), polygon(RING[::-1]),
        polygon(RING, HOLE), polygon(HOLE), polygon(WEST), polygon(DATE_LINE),
        polygon([[0, 85], [120, 85], [-120, 85], [0, 85]]),
        polygon(HOLE, crs=crs(STRICT)), polygon(HOLE[::-1], crs=crs(STRICT)),
        polygon(RING, crs=crs(STRICT)), polygon(RING[::-1], crs=crs(STRICT)),
        geo("MultiPolygon", [[RING], [WEST]]), geo("MultiPolygon", [[RING, HOLE], [DATE_LINE]]),
        collection(point(INNER)), collection(point(INNER), polygon(WEST)), collection(polygon(RING)),
        collection(polygon(WEST), geo("LineString", CROSS)),
    ]:
        yield geometry(obj)


def malformed():
    for pair in [[float("nan"), 0], [0, float("inf")], [float("-inf"), 1],
                 [Decimal128("NaN"), 1], [1, 2, float("nan")], [float("inf"), "a"]]:
        yield geometry(pair)
        yield geometry(point(pair))
        yield geometry(geo("LineString", [INNER, pair]))
        yield {"$center": [pair, 2]}
        yield {"$box": [pair, CORNER]}
    yield from [None, 0, "a", True, [], {}, [1, 1], {"$uniqueDocs": 0},
                {"$custom": 2}, polygon(RING), {"$uniqueDocs": "any", **BOX},
                {**BOX, "$uniqueDocs": False}, {**BOX, **CIRCLE}, {**AREA, **BOX},
                {**BOX, **AREA}, {**AREA, "$maxDistance": 2}, {**BOX, "$invalid": 1}]
    for name in ["$box", "$center", "$centerSphere", "$polygon", "$geometry"]:
        for arg in [
            None, "bad", True, 1, {}, [], [1, 2], [INNER], [[], []], [[0], INNER], [[1, "x"], ORIGIN],
            [[1, 2, 3], INNER], [INNER, INNER], [INNER, INNER, INNER], [INNER, -1], [INNER, None],
            [INNER, "1"], [INNER, 1, 2], [[181, 90], 1], [[0, -91], 0], {"a": INNER, "b": OUTER},
            [INNER, float("inf")], [INNER, float("nan")], {"x": 1, "y": 1, "z": 1},
        ]:
            yield {name: arg}
    for kind in ["Point", "LineString", "Polygon", "MultiPoint", "MultiLineString",
                 "MultiPolygon", "GeometryCollection", "point", "Triangle"]:
        yield geometry({"type": kind})
        for coords in [None, "no", {}, [], ["a", None], [1], [1, "a"], [1, 1], [1, 2, 3],
                       [181, 91], [INNER], [INNER, INNER], [INNER, CORNER], [None], [[]],
                       [[INNER]], [[INNER, CORNER]], [[INNER, CORNER, INNER]], [[RING]],
                       [{"x": 1, "y": 1}, CORNER]]:
            yield geometry(geo(kind, coords))
    for item in [None, 1, {}, [], {"type": 1}, {"type": "name"}, {"type": "name", "properties": {}},
                 crs(None), crs("test"), crs("EPSG:4326"), crs("urn:ogc:def:crs:OGC:1.3:CRS84"),
                 crs("urn:ogc:def:crs:EPSG::4326"), crs(STRICT)]:
        for obj in [point(INNER), polygon(RING), geo("MultiPolygon", [[RING]])]:
            yield geometry({**obj, "crs": item})
    for items in [None, 1, {}, [], [1], [[]], [INNER], [{}], [point(INNER)], [collection(point(INNER))]]:
        yield geometry({"type": "GeometryCollection", "geometries": items})
    for obj in [
        polygon([ORIGIN, CORNER, [0, 2], [2, 0], ORIGIN]),
        polygon(RING, WEST), polygon(RING, RING), polygon([ORIGIN, INNER, CORNER, INNER, ORIGIN]),
        polygon([ORIGIN, ORIGIN, INNER, INNER, ORIGIN]), polygon([INNER] * 4),
        polygon(RING, HOLE, crs=crs(STRICT)), geo("LineString", [INNER, INNER, CORNER]),
    ]:
        yield geometry(obj)


def cases():
    for op in [WITHIN, "$within", INTERSECT]:
        for i, shape in enumerate(shapes()):
            query = {"x": {op: shape}}
            yield f"{op}-shape-{i}", find(query, batch=1), []
            yield f"{op}-pipeline-{i}", aggregate([
                {"$set": {"copy": "$x"}}, {"$match": {"copy": {op: shape}}},
                {"$sort": {"_id": 1}}, {"$project": {"_id": 1}},
            ], 3, "c"), []
        for i, value in enumerate(malformed()):
            yield f"{op}-parser-{i}", find({"x": {op: value}}), []
        for i, shape in enumerate([BOX, AREA, PLACE, {}]):
            cond = {op: shape}
            for j, query in enumerate([
                {"a.b": cond}, {"a.0.b": cond}, {"a": {"$elemMatch": {"b": cond}}},
                {"x": {"$elemMatch": cond}}, {"x": {"$not": cond}},
                {"$or": [{"x": cond}, {"_id": 103}]}, {"$nor": [{"x": cond}]},
                {"x": {"$exists": True, **cond}}, {"x": {**cond, "$exists": True}},
                {"x": {**cond, "$invalid": 1}}, {"x": {"$lt": 1, **cond}},
            ]):
                yield f"{op}-compose-{i}-{j}", find(query), []
            query = {"x": cond}
            for j, options in enumerate([{"apiVersion": "1", "apiStrict": True},
                                         {"hint": "absent"}, {"hint": "_id_"}, {"hint": {"$natural": -1}}]):
                yield f"{op}-option-{i}-{j}", find(query, **options), []
            yield f"{op}-view-{i}", find(query, "v"), []


def membership():
    for i, cond in enumerate([{WITHIN: AREA}, {INTERSECT: AREA}, {WITHIN: BOX}, {"$within": SPHERE}]):
        name = f"partial_{i}"
        query = {"x": cond}
        changes = [{"insert": name, "documents": [{"_id": n, "tag": 1, "x": value}
                    for n, value in enumerate([INNER, OUTER, point(OUTER), polygon(HOLE)])]}]
        create = {"createIndexes": name, "indexes": [
            {"name": "inside", "key": {"tag": 1}, "partialFilterExpression": query}]}
        yield f"partial-create-{i}", changes, create
        yield f"partial-repeat-{i}", [], create
        for j, point_value in enumerate([None, INNER, OUTER]):
            if point_value:
                yield f"partial-move-{i}-{j}", [], {"update": name, "updates": [
                    {"q": {}, "u": {"$set": {"x": point_value}}, "multi": True}]}
            yield f"partial-hint-{i}-{j}", [], {"count": name, "query": {"tag": 1}, "hint": "inside"}
            yield f"partial-index-{i}-{j}", [], {"count": name, "query": {"tag": 1, **query}}
            yield f"partial-other-{i}-{j}", [], {"count": name, "query": {"tag": 1, "x": {INTERSECT: PLACE}}}
        yield f"partial-drop-{i}", [], {"dropIndexes": name, "index": "inside"}

    match = {WITHIN: BOX}
    yield "positional", [{"insert": "positions", "documents": [
        {"_id": 1, "a": [{"p": OUTER}, {"p": INNER}, {"p": point(ORIGIN)}]}]}], {
        "findAndModify": "positions", "query": {"a.p": match}, "update": {"$set": {"a.$.hit": True}}, "new": True,
    }
    yield "array-filters", [], {
        "findAndModify": "positions", "query": {"_id": 1}, "update": {"$set": {"a.$[i].tag": 1}},
        "arrayFilters": [{"i.p": match}], "new": True,
    }
    yield "pull", [], {
        "findAndModify": "positions", "query": {"_id": 1}, "update": {"$pull": {"a": {"p": match}}}, "new": True,
    }
    yield "upsert-and-error", [], {"update": "positions", "ordered": False, "updates": [
        {"q": {"_id": 2, "p": match}, "u": {"$set": {"p": INNER}}, "upsert": True},
        {"q": {"p": {WITHIN: {}}}, "u": {"$set": {"p": OUTER}}},
    ]}
    yield "upsert-fields", [], {"findAndModify": "positions", "query": {"_id": 2}, "remove": True}
    for name, statement in [("insert", {"documents": [{"_id": 3, "p": INNER}]}),
                            ("update", {"updates": [{"q": {"p": match}, "u": {"$set": {"p": OUTER}}}]}),
                            ("delete", {"deletes": [{"q": {"p": match}, "limit": 0}]})]:
        yield f"unacknowledged-{name}", [], {name: "positions", **statement, "writeConcern": {"w": 0}}


def commands():
    yield from membership()
    for i, cond in enumerate([{WITHIN: BOX}, {"$within": CIRCLE}, {WITHIN: AREA},
                              {INTERSECT: PLACE}, {INTERSECT: AREA}, {WITHIN: {}}]):
        query = {"x": cond}
        yield f"count-{i}", [], {"count": "c", "query": query}
        yield f"distinct-{i}", [], {"distinct": "c", "query": query, "key": "_id"}
        yield f"update-{i}", [], {"update": "c", "updates": [
            {"q": query, "u": {"$set": {"tag": i}}, "multi": True}]}
        yield f"affected-{i}", [], {"distinct": "c", "key": "_id", "query": {"tag": i}}
        yield f"find-modify-{i}", [], {"findAndModify": "c", "query": query, "sort": {"_id": 1},
                                      "update": {"$inc": {"n": 1}}, "new": True}
    for i, query in enumerate([{"x": {INTERSECT: PLACE}}, {"x": {WITHIN: CIRCLE}},
                               {"x": {WITHIN: AREA}}, {"x": {INTERSECT: {}}}]):
        yield f"delete-{i}", [], {"delete": "c", "deletes": [{"q": query, "limit": 0}]}
        yield f"remaining-{i}", [], {"distinct": "c", "key": "_id"}
    for i, cond in enumerate([{WITHIN: BOX}, {INTERSECT: AREA}, {WITHIN: AREA}]):
        name = f"valid_{i}"
        yield f"validator-{i}", [], {"create": name, "validator": {"x": cond}}
        yield f"validated-{i}", [], {"insert": name, "documents": [
            {"_id": 1, "x": INNER}, {"_id": 2, "x": point(INNER)}]}


def capture(address, client):
    return (capture_pipeline(address, client, DB, SETUP, cases())
            + capture_commands(address, client, DB, commands()))


def geo_predicates_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        for options in [{}, {"server_api": ServerApi("1", strict=True)}]:
            with client(address, **options) as connection:
                places = connection[DB].places
                places.drop()
                places.insert_many([{"_id": i, "loc": value} for i, value in enumerate([
                    ORIGIN, INNER, OUTER, point(INNER), point([179, 0]), [-179, 0],
                ])])
                wraps = {"loc": {INTERSECT: geometry(polygon(DATE_LINE))}}
                nearby = {"loc": {WITHIN: AREA}}
                assert [d["_id"] for d in places.find(wraps).sort("_id").batch_size(1)] == [4, 5]
                assert places.count_documents(nearby) == 3
                assert places.update_many(wraps, {"$set": {"wrapped": True}}).modified_count == 2
                wrapped = {"wrapped": True}
                assert [d["_id"] for d in places.find(wrapped).sort("_id")] == [4, 5]
                if options:
                    try:
                        places.distinct("_id", wrapped)
                        raise AssertionError("distinct accepted with apiStrict")
                    except OperationFailure as error:
                        assert error.code == 323, error.details
                else:
                    assert sorted(places.distinct("_id", wrapped)) == [4, 5]
                assert places.delete_many(nearby).deleted_count == 3
                assert places.count_documents({}) == 3
    return checks + 14
